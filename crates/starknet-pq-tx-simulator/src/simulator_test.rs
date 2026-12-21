use super::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn test_live_load_is_bounded_and_pauses_at_zero() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("load.json");
    fs::write(&path, r#"{"active_accounts":8192,"target_tps":100}"#).unwrap();
    assert_eq!(
        Load::read(&path).unwrap(),
        Load {
            num_active_accounts: 8192,
            signing_workers: 1,
            interval: MIN_PAYMENT_INTERVAL
        }
    );
    for (rate, nanos) in [(1, 1_000_000_000), (6, 166_666_666)] {
        fs::write(
            &path,
            format!(r#"{{"active_accounts":2,"target_tps":{rate}}}"#),
        )
        .unwrap();
        assert_eq!(
            Load::read(&path).unwrap().interval,
            Duration::from_nanos(nanos)
        );
    }
    for value in [
        r#"{"active_accounts":0,"target_tps":1}"#,
        r#"{"active_accounts":2,"target_tps":0}"#,
    ] {
        fs::write(&path, value).unwrap();
        assert!(Load::read(&path).unwrap().paused());
    }
    for (value, kind) in [
        (r#"{"active_accounts":2"#, io::ErrorKind::UnexpectedEof),
        (
            r#"{"active_accounts":1,"target_tps":2}"#,
            io::ErrorKind::InvalidInput,
        ),
        (
            r#"{"active_accounts":8193,"target_tps":2}"#,
            io::ErrorKind::InvalidInput,
        ),
        (
            r#"{"active_accounts":2,"target_tps":2.35}"#,
            io::ErrorKind::InvalidData,
        ),
        (
            r#"{"active_accounts":2,"target_tps":-1}"#,
            io::ErrorKind::InvalidData,
        ),
        (
            r#"{"active_accounts":2,"target_tps":101}"#,
            io::ErrorKind::InvalidInput,
        ),
        (
            r#"{"active_accounts":2,"target_tps":2,"extra":3}"#,
            io::ErrorKind::InvalidData,
        ),
    ] {
        fs::write(&path, value).unwrap();
        let error = Load::read(&path).unwrap_err();
        assert_eq!(error.kind(), kind, "{value}");
        assert!(error.to_string().contains(&path.display().to_string()));
    }
    fs::write(&path, [b' '; 1025]).unwrap();
    assert_eq!(
        Load::read(&path).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn test_success_keeps_the_target_cadence_and_idle_workers_get_a_future_retry() {
    let interval = Duration::from_millis(100);
    let load = Load::new(2, interval, 2).unwrap();
    let due = Instant::now();
    let now = due + Duration::from_millis(30);
    assert_eq!(load.next_send(due, now, true), due + interval);
    assert_eq!(load.next_send(due, now, false), now + interval);
    // Even if both slots become free at once after a missed tick, start only one job.
    for late in [due + interval, now + interval, due + 10 * interval] {
        assert_eq!(load.next_send(due, late, true), late + interval);
        assert_eq!(load.next_send(due, late, false), late + interval);
    }
}

#[test]
fn test_two_completions_after_saturation_start_only_one_job_in_the_interval() {
    let interval = Duration::from_millis(100);
    let load = Load::new(4, interval, 2).unwrap();
    let first_tick = Instant::now();
    let mut next_send = first_tick;
    let mut num_signing = 0;
    let mut turn = |now, num_completed| {
        num_signing -= num_completed;
        load.start_if_due(&mut next_send, now, num_signing, || {
            num_signing += 1;
            true
        });
        num_signing
    };

    assert_eq!(turn(first_tick, 0), 1);
    assert_eq!(turn(first_tick + interval, 0), 2);
    assert_eq!(turn(first_tick + 2 * interval, 0), 2);
    let completion = first_tick + 5 * interval;
    assert_eq!(turn(completion, 1), 2);
    assert_eq!(turn(completion + Duration::from_micros(1), 1), 1);
    assert_eq!(turn(completion + interval, 0), 2);
}

#[test]
fn test_signing_workers_are_bounded_independently_of_the_target() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("load.json");
    for count in [0, 1, 8, 16, 64, 65] {
        fs::write(
            &path,
            format!(r#"{{"active_accounts":500,"target_tps":2,"signing_workers":{count}}}"#),
        )
        .unwrap();
        let load = Load::read(&path);
        if matches!(count, 0 | 65) {
            assert_eq!(load.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        } else {
            assert_eq!(
                load.unwrap(),
                Load {
                    num_active_accounts: 500,
                    interval: Duration::from_millis(500),
                    signing_workers: count,
                }
            );
        }
    }
}

#[test]
fn the_payment_interval_spreads_the_payments_per_block_over_the_block_interval() {
    assert_eq!(payment_interval(5, 10), Duration::from_secs(2));
    assert_eq!(payment_interval(141, 60), Duration::from_millis(425));
    assert_eq!(payment_interval(283, 180), Duration::from_millis(636));
    // One payment per block, however long the block interval: not one a minute.
    assert_eq!(payment_interval(1, 600), Duration::from_secs(600));
    assert_eq!(payment_interval(5, 3_600), Duration::from_secs(720));
    assert_eq!(payment_interval(1, 86_400), Duration::from_secs(86_400));
    // And no faster than the transaction simulator sends.
    assert_eq!(payment_interval(1_024, 1), MIN_PAYMENT_INTERVAL);
    assert_eq!(payment_interval(100, 1), MIN_PAYMENT_INTERVAL);
    assert_eq!(payment_interval(99, 1), Duration::from_millis(10));
    assert_eq!(payment_interval(50, 1), Duration::from_millis(20));
    assert_eq!(payment_interval(u64::MAX, 1), MIN_PAYMENT_INTERVAL);
    // The default is the default number of payments over the default block interval.
    assert_eq!(
        SimulatorConfig::default().payment_interval,
        Duration::from_secs(4)
    );
}
