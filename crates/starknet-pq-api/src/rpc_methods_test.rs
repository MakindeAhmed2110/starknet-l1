use ledger_core::{Delay, GasPrice};
use starknet_pq_p2p::broken_invariant::BrokenInvariant;
use starknet_pq_p2p::hash::{BlockHash, Digest, TxHash};
use starknet_pq_p2p::units::Height;
use starknet_pq_pow::work::Work;

use super::*;

#[test]
fn a_refusal_carries_the_nonce_and_the_pool_transaction_of_the_turn_that_refused() {
    assert_eq!(
        refusal_error(Refusal::Expired, PolicyAction::Alert, Nonce(7), None),
        ApiError::NonceTooLow {
            expected_nonce: Nonce(7)
        }
    );
    assert_eq!(
        refusal_error(Refusal::NonceTooHigh, PolicyAction::Alert, Nonce(7), None),
        ApiError::NonceTooHigh {
            expected_nonce: Nonce(7)
        }
    );
    assert_eq!(
        refusal_error(
            Refusal::ReplacementUnderpriced,
            PolicyAction::Alert,
            Nonce(7),
            Some(TxHash(Digest([2; 32])))
        ),
        ApiError::ReplacementUnderpriced {
            pool_tx_hash: Some(TxHash(Digest([2; 32])))
        }
    );
}

#[test]
fn every_other_refusal_maps_to_its_own_error() {
    for (refusal, error) in [
        (Refusal::InsufficientFunds, ApiError::InsufficientFunds),
        (Refusal::PoolFull, ApiError::PoolFull),
        (Refusal::WaitingFull, ApiError::WaitingFull),
    ] {
        assert_eq!(
            refusal_error(refusal, PolicyAction::Alert, Nonce(7), None),
            error,
            "{refusal:?}"
        );
    }
}

#[test]
fn test_rule_failures_report_the_matching_rpc_error() {
    let change = |err| TxFailure::Preparation(PreparationError::ChangeConfig(err));
    let alert = |err| TxFailure::Preparation(PreparationError::Alert(err));
    for (failure, error) in [
        (
            TxFailure::Preparation(PreparationError::PendingChange),
            ApiError::TransferBlocked,
        ),
        (
            change(PolicyChangeError::LongerDelay {
                previous: Delay::SixHours,
                proposed: Delay::OneDay,
            }),
            ApiError::ChangeDelayLongerThanPending,
        ),
        (
            change(PolicyChangeError::TooEarly { allowed_at: 600 }),
            ApiError::ChangeReplacementTooEarly {
                replacement_allowed_at: 600,
            },
        ),
        (
            TxFailure::PriorityFeeAboveCap {
                priority: GasPrice(4),
                cap: GasPrice(3),
            },
            ApiError::PriorityAboveCap {
                priority: GasPrice(4),
                cap: GasPrice(3),
            },
        ),
        (
            TxFailure::Preparation(PreparationError::Signers(SignerError::WatcherDisabled)),
            ApiError::RoleDisabled {
                role: Role::Watcher,
            },
        ),
        (
            TxFailure::Body(ActionBodyError::InvalidAlertLevel),
            ApiError::InvalidAlertLevel,
        ),
        (
            alert(AlertTransitionError::Unchanged {
                level: Delay::TwoHours,
            }),
            ApiError::AlertLevelUnchanged,
        ),
        (
            alert(AlertTransitionError::TooEarly {
                lowering_allowed_at: 8000,
            }),
            ApiError::AlertLoweringTooEarly {
                lowering_allowed_at: 8000,
            },
        ),
        (
            TxFailure::Body(ActionBodyError::PriorityAbovePrice),
            ApiError::PriorityAbovePrice,
        ),
        (
            TxFailure::Body(ActionBodyError::ZeroTransferAmount),
            ApiError::ZeroTransferAmount,
        ),
        (TxFailure::Overflow, ApiError::ArithmeticOverflow),
    ] {
        assert_eq!(
            refusal_error(
                Refusal::RuleNotMet(failure),
                PolicyAction::Alert,
                Nonce(7),
                None
            ),
            error,
            "{failure:?}"
        );
    }
    let failure = TxFailure::BrokenInvariant(BrokenInvariant::DelayedAmountsOverflow);
    assert!(matches!(
        rule_error(PolicyAction::Alert, failure),
        ApiError::Internal { .. }
    ));
    assert_eq!(
        signature_error(
            PolicyAction::Alert,
            RoleListError::InvalidSignature(SignaturePosition::Sender(2))
        ),
        ApiError::InvalidSignature {
            role: Role::Watcher,
            signature_index: 2
        }
    );
    assert_eq!(
        signature_error(
            PolicyAction::Alert,
            RoleListError::DuplicateSigner(SignaturePosition::Guardian(1))
        ),
        ApiError::DuplicateSigner {
            role: Role::Guardian,
            signature_index: 1
        }
    );
}

#[test]
fn a_read_pinned_to_another_block_than_the_head_fails_and_names_the_head() {
    let head = ChainHead {
        hash: BlockHash(Digest([1; 32])),
        height: Height(9),
        total_work: Work::from(10),
    };
    let pinned = |digest| Some(DigestParam(Digest(digest)));
    assert_eq!(check_pinned(None, head), Ok(()));
    assert_eq!(check_pinned(pinned([1; 32]), head), Ok(()));
    assert_eq!(
        check_pinned(pinned([3; 32]), head),
        Err(ApiError::HeadMoved { head: head.into() })
    );
}
