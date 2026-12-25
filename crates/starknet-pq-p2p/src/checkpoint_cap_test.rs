use crate::checkpoint_cap::{CheckpointCap, CheckpointCapOutOfRange, MAX_CHECKPOINT_CAP};

#[test]
fn a_cap_is_from_two_checkpoints_to_the_largest() {
    for too_few in [0, 1] {
        assert_eq!(
            CheckpointCap::new(too_few),
            Err(CheckpointCapOutOfRange { value: too_few })
        );
    }
    assert_eq!(CheckpointCap::new(2).map(CheckpointCap::get), Ok(2));
    assert_eq!(
        CheckpointCap::new(MAX_CHECKPOINT_CAP).map(CheckpointCap::get),
        Ok(1_000_000)
    );
    assert_eq!(
        CheckpointCap::new(MAX_CHECKPOINT_CAP + 1),
        Err(CheckpointCapOutOfRange { value: 1_000_001 })
    );
    assert_eq!(
        CheckpointCapOutOfRange { value: 1 }.to_string(),
        "the cap on kept checkpoints is 1, and must be 2..=1000000"
    );
}
