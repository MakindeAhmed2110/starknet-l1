//! The methods of the API, on a node's handle.

use std::sync::Arc;

use jsonrpsee::RpcModule;
use jsonrpsee::core::RegisterMethodError;
use jsonrpsee::types::error::ErrorCode;
use jsonrpsee::types::{ErrorObjectOwned, Params};
use ledger_core::{ActionBodyError, decode_exact};
use starknet_pq_net::service::{AccountAtTip, BlockParts, NodeHandle};
use starknet_pq_p2p::node::{Placement, Refusal, SubmitOutcome};
use starknet_pq_p2p::storage::ChainTip;
use starknet_pq_p2p::transaction::{MAX_TRANSACTION_BYTES, Transaction};
use starknet_pq_p2p::tx_execution::TxFailure;
use tokio::sync::Semaphore;
use tracing::debug;

use crate::api_error::ApiError;
use crate::hex_param::{DigestParam, from_hex};
use crate::method_params::{AccountParams, BlockParams, StatusParams, SubmitParams};
use crate::method_results::{
    AccountResult, BlockResult, StatusName, SubmitResult, TipResult, TxStatusResult,
};
use crate::network_info::NetworkInfo;

/// The network's parameters and the build.
pub const GET_NETWORK: &str = "spq_getNetwork";
/// The tip and the next block's base price.
pub const GET_TIP: &str = "spq_getTip";
/// An account's record at the tip, and its pool transaction.
pub const GET_ACCOUNT: &str = "spq_getAccount";
/// Hands the node a transaction.
pub const SUBMIT_TRANSACTION: &str = "spq_submitTransaction";
/// Where the node holds a transaction.
pub const GET_TRANSACTION_STATUS: &str = "spq_getTransactionStatus";
/// A stored block's header and transaction list.
pub const GET_BLOCK: &str = "spq_getBlock";

/// What every method works on.
pub struct ApiContext {
    node: NodeHandle,
    network: NetworkInfo,
    /// One permit per signature being verified: a submission waits for one, so submissions
    /// cannot take every core.
    signature_checks: Arc<Semaphore>,
}

/// The API's methods on `node`, answering `spq_getNetwork` with `network` and verifying at
/// most `max_signature_checks` submitted signatures at once.
///
/// # Errors
///
/// Never in practice: only if two methods were registered under one name.
pub fn rpc_module(
    node: NodeHandle,
    network: NetworkInfo,
    max_signature_checks: usize,
) -> Result<RpcModule<ApiContext>, RegisterMethodError> {
    let mut module = RpcModule::new(ApiContext {
        node,
        network,
        signature_checks: Arc::new(Semaphore::new(max_signature_checks.max(1))),
    });
    module.register_async_method(
        GET_NETWORK,
        |_params: Params<'static>, context, _| async move {
            Ok::<_, ErrorObjectOwned>(context.network.clone())
        },
    )?;
    module.register_async_method(GET_TIP, |_params: Params<'static>, context, _| async move {
        get_tip(&context).await
    })?;
    module.register_async_method(
        GET_ACCOUNT,
        |params: Params<'static>, context, _| async move {
            let params = params.parse::<AccountParams>()?;
            Ok::<_, ErrorObjectOwned>(get_account(&context, params).await?)
        },
    )?;
    module.register_async_method(
        SUBMIT_TRANSACTION,
        |params: Params<'static>, context, _| async move {
            let params = params.parse::<SubmitParams>().map_err(|error| {
                debug!(target: "api", ?error, "invalid submission parameters");
                ErrorCode::InvalidParams
            })?;
            submit_transaction(&context, params).await
        },
    )?;
    module.register_async_method(
        GET_TRANSACTION_STATUS,
        |params: Params<'static>, context, _| async move {
            let params = params.parse::<StatusParams>()?;
            Ok::<_, ErrorObjectOwned>(get_transaction_status(&context, params).await?)
        },
    )?;
    module.register_async_method(
        GET_BLOCK,
        |params: Params<'static>, context, _| async move {
            let params = params.parse::<BlockParams>()?;
            Ok::<_, ErrorObjectOwned>(get_block(&context, params).await?)
        },
    )?;
    Ok(module)
}

/// Fails a read pinned to `at` when it was made at another tip.
fn check_pinned(at: Option<DigestParam>, tip: ChainTip) -> Result<(), ApiError> {
    match at {
        Some(at) if at.block_hash() != tip.hash => Err(ApiError::TipMoved { tip: tip.into() }),
        _ => Ok(()),
    }
}

async fn get_tip(context: &ApiContext) -> Result<TipResult, ApiError> {
    // The tip's header is always in the node's index; without it the node is not sound.
    let tip = context
        .node
        .tip_with_header()
        .await?
        .ok_or_else(|| ApiError::Internal {
            reason: "the tip header is missing".to_owned(),
        })?;
    Ok(tip.into())
}

async fn get_account(
    context: &ApiContext,
    params: AccountParams,
) -> Result<AccountResult, ApiError> {
    let address = params.address.address();
    let account = context.node.account_at_tip(address).await?;
    check_pinned(params.at, account.tip)?;
    AccountResult::new(address, &account, &context.network.delay_params)
}

async fn get_transaction_status(
    context: &ApiContext,
    params: StatusParams,
) -> Result<TxStatusResult, ApiError> {
    let tx_id = params.hash.tx_hash();
    let status = context.node.tx_status(tx_id).await?;
    check_pinned(params.at, status.tip)?;
    TxStatusResult::new(tx_id, status)
}

async fn get_block(
    context: &ApiContext,
    params: BlockParams,
) -> Result<Option<BlockResult>, ApiError> {
    let parts = BlockParts {
        bodies: params.bodies,
        releases: params.releases,
    };
    // The raw form holds the bodies' bytes, so it reads the bodies whether or not their
    // decoded form was asked for.
    let parts_to_read = BlockParts {
        bodies: params.bodies || params.raw,
        ..parts
    };
    let block = context
        .node
        .block_contents(params.block_id.0, parts_to_read)
        .await?;
    let Some(block) = block else {
        return Ok(None);
    };
    let result = BlockResult::new(&block, parts)?;
    if !params.raw {
        return Ok(Some(result));
    }
    let aux_pow = context.node.aux_pow(block.hash).await?;
    result.with_raw(&block, aux_pow.as_ref()).map(Some)
}

/// The error of a refused transaction. `sender_account` is the sender's account as the node
/// held it in the turn that refused the transaction, so the nonce and the pool transaction an
/// error carries are those the refusal was decided against.
fn refusal_error(refusal: Refusal, sender_account: &AccountAtTip) -> ApiError {
    let expected_nonce = sender_account.record.nonce.0;
    match refusal {
        Refusal::Expired => ApiError::NonceExpired { expected_nonce },
        Refusal::NonceAhead => ApiError::NonceAhead { expected_nonce },
        Refusal::MarginNotMet => ApiError::MarginNotMet {
            pool_tx: sender_account.pool_tx,
        },
        Refusal::BalanceNotCovered => ApiError::BalanceNotCovered,
        Refusal::PoolFull => ApiError::PoolFull,
        Refusal::WaitingFull => ApiError::WaitingFull,
        Refusal::RuleNotMet(failure) => rule_error(failure),
    }
}

/// Stateless checks and execution can report the same validation failures.
fn rule_error(failure: TxFailure) -> ApiError {
    match failure {
        TxFailure::NoRecipient => ApiError::EmptyTransferList,
        TxFailure::Body(ActionBodyError::NonPositiveAmount) => ApiError::ZeroTransferAmount,
        TxFailure::DisabledScheme
        | TxFailure::WrongNetwork { .. }
        | TxFailure::Body(
            ActionBodyError::GuardianSignsOnlyChanges
            | ActionBodyError::RecoveryChangesOtherFields
            | ActionBodyError::AlertSignedWithCustodian,
        ) => ApiError::NeverIncludable,
        TxFailure::Overflow => ApiError::ArithmeticOverflow,
        TxFailure::TransferBlockedByPendingChange => ApiError::TransferBlocked,
        TxFailure::ChangeWeakerThanPending { pending_signer_set } => {
            ApiError::ChangeWeakerThanPending { pending_signer_set }
        }
        TxFailure::ChangeInsideSpacing { spacing_end } => {
            ApiError::ChangeInsideSpacing { spacing_end }
        }
        TxFailure::SignerSetNotAllowed { signer_set } => {
            ApiError::SignerSetNotAllowed { signer_set }
        }
        TxFailure::PriorityFeeAboveCap { priority, cap } => {
            ApiError::PriorityAboveCap { priority, cap }
        }
        TxFailure::WatchtowerNotOnWhitelist { watchtower } => {
            ApiError::WatchtowerNotOnWhitelist { watchtower }
        }
        TxFailure::ConfigNamesItself => ApiError::ConfigNamesItself,
        TxFailure::AlertLevelNamesNoStep { level } => ApiError::AlertLevelNamesNoStep { level },
        TxFailure::AlertStepNotAboveActive { active_level } => {
            ApiError::AlertNotAboveActive { active_level }
        }
        TxFailure::RecoveryOff => ApiError::RecoveryOff,
        TxFailure::BrokenInvariant(invariant) => ApiError::Internal {
            reason: format!("{invariant:?}"),
        },
        // The rules without a code of their own. Listed, so that a new rule is given its
        // error here and does not fall under this one unseen.
        TxFailure::Nonce { .. }
        | TxFailure::DelayNotAllowed(_)
        | TxFailure::NotAKey { .. }
        | TxFailure::ThresholdNotMet { .. }
        | TxFailure::SignersNotOfSignerSet { .. }
        | TxFailure::ChangeInvalid(_)
        | TxFailure::TimestampPastBound { .. }
        | TxFailure::PriceBelowBase
        | TxFailure::Balance => ApiError::RuleNotMet {
            rule: format!("{failure:?}"),
        },
    }
}

async fn submit_transaction(
    context: &ApiContext,
    params: SubmitParams,
) -> Result<SubmitResult, ErrorObjectOwned> {
    let bytes = from_hex(&params.transaction, MAX_TRANSACTION_BYTES).map_err(|error| {
        debug!(target: "api", %error, "invalid transaction hex");
        ErrorCode::InvalidParams
    })?;
    let transaction: Transaction = decode_exact(&bytes).map_err(|error| {
        debug!(target: "api", %error, "malformed transaction");
        ApiError::MalformedTransaction
    })?;
    // The signature is verified here, off the node's service loop, so one that does not verify
    // never takes the loop's time. The node verifies again what it is handed, as it does a
    // transaction from a peer.
    let permit = Arc::clone(&context.signature_checks)
        .acquire_owned()
        .await
        .map_err(|_| ApiError::Internal {
            reason: "signature checks are closed".to_owned(),
        })?;
    let (transaction, verifies) = tokio::task::spawn_blocking(move || {
        let verifies = transaction.verify_signatures().is_ok();
        drop(permit);
        (transaction, verifies)
    })
    .await
    .map_err(|error| ApiError::Internal {
        reason: format!("signature verification task failed: {error}"),
    })?;
    if !verifies {
        return Err(ApiError::InvalidSignature.into());
    }
    let tx_id = transaction.tx_hash();
    let report = context
        .node
        .submit_transaction_reporting(transaction)
        .await
        .map_err(ApiError::from)?;
    let status = match report.outcome {
        SubmitOutcome::Placed(Placement::Pool) => StatusName::Pool,
        SubmitOutcome::Placed(Placement::Waiting) => StatusName::Waiting,
        SubmitOutcome::AlreadyIncluded => StatusName::Included,
        SubmitOutcome::Placed(Placement::Refused(refusal)) => {
            return Err(refusal_error(refusal, &report.sender_account).into());
        }
        SubmitOutcome::InvalidSignature => return Err(ApiError::InvalidSignature.into()),
        SubmitOutcome::NeverIncludable(failure) => return Err(rule_error(failure).into()),
    };
    Ok(SubmitResult::new(tx_id, status))
}

#[cfg(test)]
#[path = "rpc_methods_test.rs"]
mod rpc_methods_test;
