use super::*;

#[test]
fn each_kind_is_counted_at_its_place_in_all() {
    // `ALL` lists each kind at the index its count is kept at.
    for (index, method) in CalledMethod::ALL.into_iter().enumerate() {
        assert_eq!(method as usize, index);
    }
    for (index, outcome) in SubmissionOutcome::ALL.into_iter().enumerate() {
        assert_eq!(outcome as usize, index);
    }
    for (index, reason) in RequestRefusal::ALL.into_iter().enumerate() {
        assert_eq!(reason as usize, index);
    }
}

#[test]
fn a_count_goes_to_its_own_counter_and_no_other() {
    let counters = MiningCounters::default();
    assert_eq!(counters.counts(), MiningCounts::default());

    counters.count_call(CalledMethod::SubmitAuxBlock);
    counters.count_call(CalledMethod::SubmitAuxBlock);
    counters.count_call(CalledMethod::Help);
    counters.count_call(CalledMethod::Help);
    counters.count_call(CalledMethod::Help);
    counters.count_call(CalledMethod::GetNetworkInfo);
    counters.count_call(CalledMethod::Other);
    counters.count_submission(SubmissionOutcome::Stored);
    counters.count_submission(SubmissionOutcome::Internal);
    counters.count_refusal(RequestRefusal::TimedOut);
    assert_eq!(
        counters.counts(),
        MiningCounts {
            calls: [0, 2, 3, 1, 1],
            submissions: [1, 0, 0, 0, 0, 0, 0, 0, 0, 1],
            refusals: [0, 0, 0, 1, 0],
        }
    );
}

#[test]
fn the_labels_are_the_metrics_own() {
    assert_eq!(
        CalledMethod::ALL.map(CalledMethod::label),
        [
            "createauxblock",
            "submitauxblock",
            "help",
            "getnetworkinfo",
            "other"
        ]
    );
    assert_eq!(
        SubmissionOutcome::ALL.map(SubmissionOutcome::label),
        [
            "stored",
            "proof_fails",
            "transaction_gone",
            "not_connected",
            "wrong_params",
            "wrong_type",
            "unknown_block",
            "syncing",
            "undecodable_proof",
            "internal"
        ]
    );
    assert_eq!(
        RequestRefusal::ALL.map(RequestRefusal::label),
        [
            "authentication",
            "malformed",
            "too_large",
            "timed_out",
            "over_capacity"
        ]
    );
}
