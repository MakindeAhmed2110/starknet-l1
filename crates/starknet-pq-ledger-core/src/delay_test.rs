use crate::{DecodeError, Delay, Encode, decode_exact};

#[test]
fn test_delay_tags_pin_durations_and_action_limits() {
    assert_eq!(
        decode_exact::<Delay>(&[]),
        Err(DecodeError::UnexpectedEnd {
            needed: 1,
            remaining: 0
        })
    );
    assert_eq!(
        decode_exact::<Delay>(&[0, 0]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
    let seconds = [
        0, 600, 1_800, 7_200, 21_600, 86_400, 172_800, 345_600, 604_800, 1_209_600, 2_419_200,
        4_838_400,
    ];
    for tag in 0..=u8::MAX {
        let result = decode_exact::<Delay>(&[tag]);
        if let Some(&duration) = seconds.get(usize::from(tag)) {
            let delay = result.unwrap();
            assert_eq!(delay.encode(), [tag]);
            assert_eq!(delay.seconds(), duration);
            assert_eq!(delay.is_transfer_delay(), tag <= 8);
            assert_eq!(delay.is_alert_level(), matches!(tag, 0 | 3..=9));
        } else {
            assert_eq!(
                result,
                Err(DecodeError::UnknownTag {
                    type_name: "Delay",
                    tag
                })
            );
        }
    }
}

#[cfg(feature = "serde")]
#[test]
fn test_a_delay_writes_its_name_in_tag_order() {
    let names = [
        "zero",
        "ten_minutes",
        "thirty_minutes",
        "two_hours",
        "six_hours",
        "one_day",
        "two_days",
        "four_days",
        "one_week",
        "two_weeks",
        "four_weeks",
        "eight_weeks",
    ];
    for (tag, name) in (0..).zip(names) {
        let delay = decode_exact::<Delay>(&[tag]).unwrap();
        assert_eq!(serde_json::to_value(delay).unwrap(), name, "{delay:?}");
    }
}
