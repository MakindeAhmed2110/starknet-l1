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
            interval: MIN_PAYMENT_INTERVAL
        }
    );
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
    let load = Load::new(2, interval).unwrap();
    let due = Instant::now();
    let now = due + Duration::from_millis(30);
    assert_eq!(load.next_send(due, now, true), due + interval);
    assert_eq!(load.next_send(due, now, false), now + interval);
    let late = now + interval;
    assert_eq!(load.next_send(due, late, true), late);
    assert_eq!(load.next_send(due, late, false), late + interval);
}
