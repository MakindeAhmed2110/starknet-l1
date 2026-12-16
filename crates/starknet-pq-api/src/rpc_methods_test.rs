use ledger_core::{AlertLevel, GasPrice, NetworkId, SignerSet};
use starknet_pq_p2p::broken_invariant::BrokenInvariant;
use starknet_pq_p2p::hash::{Address, BlockHash, Digest, TxHash};
use starknet_pq_p2p::node::ConfigAtTip;
use starknet_pq_p2p::storage::AccountRecord;
use starknet_pq_p2p::transaction::{Amount, Nonce};
use starknet_pq_p2p::units::Height;
use starknet_pq_pow::work::Work;

use super::*;

/// The sender's account in the turn that refused a transaction: nonce 7, and a transaction
/// in the pool.
fn sender_account() -> AccountAtTip {
    AccountAtTip {
        tip: ChainTip {
            hash: BlockHash(Digest([1; 32])),
            height: Height(9),
            total_work: Work::from(10),
        },
        record: AccountRecord {
            balance: Amount(5),
            nonce: Nonce(7),
            ..AccountRecord::default()
        },
        config: Ok(ConfigAtTip::initial(Address::default(), 0)),
        pool_tx: Some(TxHash(Digest([2; 32]))),
    }
}

#[test]
fn a_refusal_carries_the_nonce_and_the_pool_transaction_of_the_turn_that_refused() {
    let account = sender_account();
    assert_eq!(
        refusal_error(Refusal::Expired, &account),
        ApiError::NonceExpired { expected_nonce: 7 }
    );
    assert_eq!(
        refusal_error(Refusal::NonceAhead, &account),
        ApiError::NonceAhead { expected_nonce: 7 }
    );
    assert_eq!(
        refusal_error(Refusal::MarginNotMet, &account),
        ApiError::MarginNotMet {
            pool_tx: Some(TxHash(Digest([2; 32])))
        }
    );
}

#[test]
fn every_other_refusal_maps_to_its_own_error() {
    let account = sender_account();
    for (refusal, error) in [
        (Refusal::BalanceNotCovered, ApiError::BalanceNotCovered),
        (Refusal::PoolFull, ApiError::PoolFull),
        (Refusal::WaitingFull, ApiError::WaitingFull),
    ] {
        assert_eq!(refusal_error(refusal, &account), error, "{refusal:?}");
    }
}

#[test]
fn test_rule_failures_report_the_matching_rpc_error() {
    let account = sender_account();
    let watchtower = Address(Digest([0xa1; 32]));
    for (failure, error) in [
        (
            TxFailure::TransferBlockedByPendingChange,
            ApiError::TransferBlocked,
        ),
        (
            TxFailure::ChangeWeakerThanPending {
                pending_signer_set: SignerSet::Both,
            },
            ApiError::ChangeWeakerThanPending {
                pending_signer_set: SignerSet::Both,
            },
        ),
        (
            TxFailure::ChangeInsideSpacing { spacing_end: 600 },
            ApiError::ChangeInsideSpacing { spacing_end: 600 },
        ),
        (
            TxFailure::SignerSetNotAllowed {
                signer_set: SignerSet::Owner,
            },
            ApiError::SignerSetNotAllowed {
                signer_set: SignerSet::Owner,
            },
        ),
        (
            TxFailure::PriorityFeeAboveCap {
                priority: GasPrice(1_001),
                cap: GasPrice(1_000),
            },
            ApiError::PriorityAboveCap {
                priority: GasPrice(1_001),
                cap: GasPrice(1_000),
            },
        ),
        (
            TxFailure::WatchtowerNotOnWhitelist { watchtower },
            ApiError::WatchtowerNotOnWhitelist { watchtower },
        ),
        (TxFailure::ConfigNamesItself, ApiError::ConfigNamesItself),
        (
            TxFailure::AlertLevelNamesNoStep {
                level: AlertLevel::High,
            },
            ApiError::AlertLevelNamesNoStep {
                level: AlertLevel::High,
            },
        ),
        (
            TxFailure::AlertStepNotAboveActive {
                active_level: AlertLevel::Low,
            },
            ApiError::AlertNotAboveActive {
                active_level: AlertLevel::Low,
            },
        ),
        (TxFailure::RecoveryOff, ApiError::RecoveryOff),
        (TxFailure::DisabledScheme, ApiError::NeverIncludable),
        (
            TxFailure::WrongNetwork {
                network: NetworkId(2),
            },
            ApiError::NeverIncludable,
        ),
        (
            TxFailure::Body(ActionBodyError::GuardianSignsOnlyChanges),
            ApiError::NeverIncludable,
        ),
        (
            TxFailure::Body(ActionBodyError::RecoveryChangesOtherFields),
            ApiError::NeverIncludable,
        ),
        (
            TxFailure::Body(ActionBodyError::AlertSignedWithCustodian),
            ApiError::NeverIncludable,
        ),
        (TxFailure::NoRecipient, ApiError::EmptyTransferList),
        (
            TxFailure::Body(ActionBodyError::NonPositiveAmount),
            ApiError::ZeroTransferAmount,
        ),
        (TxFailure::Overflow, ApiError::ArithmeticOverflow),
        // A rule of the state that is broken is the node's fault, not a rule the transaction
        // does not meet.
        (
            TxFailure::BrokenInvariant(BrokenInvariant::DelayedAmountsOverflow),
            ApiError::Internal {
                reason: "DelayedAmountsOverflow".to_owned(),
            },
        ),
    ] {
        assert_eq!(
            refusal_error(Refusal::RuleNotMet(failure), &account),
            error,
            "{failure:?}"
        );
    }
}

#[test]
fn a_read_pinned_to_another_block_than_the_tip_fails_and_names_the_tip() {
    let tip = sender_account().tip;
    let pinned = |digest| Some(DigestParam(Digest(digest)));
    assert_eq!(check_pinned(None, tip), Ok(()));
    assert_eq!(check_pinned(pinned([1; 32]), tip), Ok(()));
    assert_eq!(
        check_pinned(pinned([3; 32]), tip),
        Err(ApiError::TipMoved { tip: tip.into() })
    );
}
