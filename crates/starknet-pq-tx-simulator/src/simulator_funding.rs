//! The shared genesis source funds instance-specific distributors. Workers never
//! spend a nonce setting up other workers.

use std::sync::Arc;

use starknet_pq_devnet_accounts::devnet_seed;
use starknet_pq_ledger_core::transaction::MAX_RECIPIENTS;
use starknet_pq_ledger_core::{
    AccountRecord, Action, Amount, BlockHash, DomainTag, GasPrice, Nonce, RoleLists, SigningKey,
    Transaction, TransactionVersion, Transfer, Transfers, TripletIndex, TxBody,
};
use starknet_pq_net::service::{NodeHandle, ServiceStopped};
use starknet_pq_p2p::node::SubmitOutcome;
use tracing::warn;

use starknet_pq_devnet::chain_params::{ChainParams, simulator_index};

const DISTRIBUTOR_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-DISTRIBUTOR/v0");
/// At maximum load, 16 distributors split 8,192 workers and pay their batch fees.
const DISTRIBUTOR_BALANCE: Amount = Amount(1_000_000_000_000_000_000);

/// A sender that spent a nonce has already received its initial credit.
pub(crate) fn missing_credit(record: &AccountRecord, target: Amount) -> Option<Amount> {
    if record.nonce != Nonce(0) || record.balance >= target {
        return None;
    }
    target.checked_sub(record.balance)
}

pub(crate) struct Funding {
    source: Arc<SigningKey>,
    params: ChainParams,
    instance: u32,
    distributors: Vec<Arc<SigningKey>>,
}

impl Funding {
    pub(crate) fn new(source: Arc<SigningKey>, params: ChainParams, instance: u32) -> Self {
        Self {
            source,
            params,
            instance,
            distributors: Vec::new(),
        }
    }

    /// Submit one batch per sender at this head. A competing instance may have
    /// spent the shared nonce. Only credits on the next head count as progress.
    pub(crate) async fn submit(
        &mut self,
        handle: &NodeHandle,
        head: BlockHash,
        missing_credits: &[(usize, Transfer)],
    ) -> Result<(), ServiceStopped> {
        if self.distributors.is_empty() {
            let scheme = self.params.schemes.first();
            let network = self.params.network.0;
            let instance = self.instance;
            self.distributors = tokio::task::spawn_blocking(move || {
                (0..MAX_RECIPIENTS)
                    .map(|index| {
                        let seed = devnet_seed(
                            DISTRIBUTOR_TAG,
                            network,
                            simulator_index(instance, index),
                            scheme,
                        );
                        Arc::new(
                            SigningKey::from_seed(scheme, &seed)
                                .expect("the seed has the scheme's length"),
                        )
                    })
                    .collect()
            })
            .await
            .expect("deriving distributor keys does not panic");
        }
        let mut to_fund = Vec::new();
        let mut batches = Vec::new();
        for (index, key) in self.distributors.iter().enumerate() {
            let account = handle.account_at_head(key.address()).await?;
            if account.head.hash != head {
                return Ok(());
            }
            if let Some(amount) = missing_credit(&account.record, DISTRIBUTOR_BALANCE) {
                to_fund.push(Transfer {
                    recipient: key.address(),
                    amount,
                });
                continue;
            }
            let transfers: Vec<_> = missing_credits
                .iter()
                .filter(|(worker, _)| worker / MAX_RECIPIENTS % MAX_RECIPIENTS == index)
                .take(MAX_RECIPIENTS)
                .map(|(_, transfer)| *transfer)
                .collect();
            if !transfers.is_empty() {
                batches.push((Arc::clone(key), account.record.nonce, transfers));
            }
        }
        if !to_fund.is_empty() {
            let source = handle.account_at_head(self.source.address()).await?;
            if source.head.hash != head {
                return Ok(());
            }
            batches.push((Arc::clone(&self.source), source.record.nonce, to_fund));
        }
        for (key, nonce, transfers) in batches {
            self.pay(handle, key, nonce, transfers).await?;
        }
        Ok(())
    }

    async fn pay(
        &self,
        handle: &NodeHandle,
        key: Arc<SigningKey>,
        nonce: Nonce,
        mut transfers: Vec<Transfer>,
    ) -> Result<(), ServiceStopped> {
        transfers.sort_unstable_by_key(|transfer| transfer.recipient);
        let priority = GasPrice(1);
        let body = TxBody {
            version: TransactionVersion::V1,
            sender: key.address(),
            nonce,
            priority,
            price: self
                .params
                .min_price
                .get()
                .checked_add(priority)
                .expect("validated simulator fee budget"),
            action: Action::Transfer {
                triplet_index: TripletIndex::new(0).expect("the initial transfer row"),
                transfers: Transfers::new(transfers)
                    .expect("at most one payment per recipient slot"),
            },
            metadata: None,
        };
        let hash = body.tx_hash(self.params.network);
        let signed = tokio::task::spawn_blocking(move || key.authorize_tx(&hash))
            .await
            .expect("devnet signer does not panic");
        let owner = match signed {
            Ok(owner) => owner,
            Err(error) => {
                warn!(target: "devnet::tx_simulator", %error, "funding signature failed");
                return Ok(());
            }
        };
        let transaction = Transaction {
            body,
            authorization: RoleLists::from_single_signers(Some(owner), None),
        };
        match handle.submit_transaction(transaction).await? {
            SubmitOutcome::Pool => {
                handle.rebroadcast_transaction(hash).await?;
            }
            SubmitOutcome::AlreadyIncluded => {}
            outcome => warn!(target: "devnet::tx_simulator", ?outcome, "funding transfer refused"),
        }
        Ok(())
    }
}
