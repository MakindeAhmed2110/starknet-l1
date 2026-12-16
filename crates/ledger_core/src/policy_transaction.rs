//! The signed transaction format for configurable account policies.
//! See ACCOUNT_TX_DESIGN.md, “Policy transaction encoding”. The live decoder still
//! reads the signer set format until the node switches to policy authorization.

use core::fmt;

use crate::transaction::have_positive_amounts;
use crate::{
    AccountPolicy, Address, Authorization, Decode, DecodeError, Delay, DomainTag, Encode, GasPrice,
    LedgerHash, LedgerHasher, Metadata, NetworkId, Nonce, PolicyAction, PolicyError, PolicyRef,
    PublicKey, Reader, RoleListError, RoleLists, SchemeSet, SignatureScheme, SignerError,
    TransactionVersion, Transfers, TripletIndex, TxHash, decode_option, encode_option,
};

/// A network-prefixed policy body can have the same bytes as a signer-set body.
/// Separate their signing domains even when both use transaction version 1.
pub const POLICY_ACTION_HASH_TAG: DomainTag = DomainTag::new("SNPQ/TX/POLICY/v0");

const TRANSFER: u8 = 0;
const CHANGE_CONFIG: u8 = 1;
const ALERT: u8 = 2;

/// A transfer or configuration change signs exactly one row index. An alert has no index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyPayload {
    /// Pay the recipients in list order.
    Transfer(TripletIndex, Transfers),
    /// Propose a complete replacement policy.
    ChangeConfig(TripletIndex, AccountPolicy),
    /// Change the alert immediately. Zero clears it.
    Alert(Delay),
}

impl PolicyPayload {
    /// The action and exact triplet to authorize against the policy in force.
    pub const fn action(&self) -> PolicyAction {
        match self {
            Self::Transfer(index, _) => PolicyAction::Transfer(*index),
            Self::ChangeConfig(index, _) => PolicyAction::ChangeConfig(*index),
            Self::Alert(_) => PolicyAction::Alert,
        }
    }
}

impl Encode for PolicyPayload {
    fn encode_to(&self, out: &mut Vec<u8>) {
        match self {
            Self::Transfer(index, transfers) => {
                out.push(TRANSFER);
                index.encode_to(out);
                transfers.encode_to(out);
            }
            Self::ChangeConfig(index, policy) => {
                out.push(CHANGE_CONFIG);
                index.encode_to(out);
                policy.encode_to(out);
            }
            Self::Alert(level) => {
                out.push(ALERT);
                level.encode_to(out);
            }
        }
    }
}

impl Decode for PolicyPayload {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match reader.read_u8()? {
            TRANSFER => Ok(Self::Transfer(
                TripletIndex::decode_from(reader)?,
                Transfers::decode_named(reader, "PolicyPayload.transfers")?,
            )),
            CHANGE_CONFIG => Ok(Self::ChangeConfig(
                TripletIndex::decode_from(reader)?,
                AccountPolicy::decode_from(reader)?,
            )),
            // Known durations outside the watcher range fail validation, not decoding.
            ALERT => Ok(Self::Alert(Delay::decode_from(reader)?)),
            tag => Err(DecodeError::UnknownTag {
                type_name: "PolicyPayload",
                tag,
            }),
        }
    }
}

/// The bytes signed by both roles after prefixing the network ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyBody {
    /// The first byte of the signed body.
    pub version: TransactionVersion,
    /// The account whose nonce and balance are charged.
    pub sender: Address,
    /// The sender's expected nonce at inclusion.
    pub nonce: Nonce,
    /// Maximum total price per unit of gas, including the producer's share.
    pub price: GasPrice,
    /// Maximum part of the price per unit of gas paid to the producer.
    pub priority: GasPrice,
    /// The action and any selected triplet index.
    pub payload: PolicyPayload,
    /// Optional signed bytes with no execution effect. All zeros differs from absence.
    pub metadata: Option<Metadata>,
}

impl PolicyBody {
    /// Check the decoded action before reading any account state.
    /// Only a configuration change consults `enabled`, the network's enabled signature
    /// schemes. Transfers and alerts ignore it.
    ///
    /// # Errors
    ///
    /// Returns the first invalid transfer, alert level or proposed policy condition.
    pub fn check(&self, enabled: SchemeSet) -> Result<(), PolicyBodyError> {
        match &self.payload {
            PolicyPayload::Transfer(_, transfers) if transfers.is_empty() => {
                Err(PolicyBodyError::EmptyTransferList)
            }
            PolicyPayload::Transfer(_, transfers)
                if !have_positive_amounts(transfers.as_slice()) =>
            {
                Err(PolicyBodyError::ZeroTransferAmount)
            }
            PolicyPayload::Alert(level) if !level.is_alert_level() => {
                Err(PolicyBodyError::InvalidAlertLevel)
            }
            PolicyPayload::ChangeConfig(_, policy) => policy
                .check_for_account(self.sender, enabled)
                .map_err(PolicyBodyError::InvalidPolicy),
            PolicyPayload::Transfer(..) | PolicyPayload::Alert(_) => Ok(()),
        }
    }

    /// Authorize the committed signers using the policies in force at this block position.
    /// Resolve due changes in the lookup and return the initial policy for an unconfigured account.
    /// Only a row requiring a guardian reads that account. The returned delay excludes alerts.
    ///
    /// # Errors
    ///
    /// Rejects a missing row, a disabled role, a wrong count or an ineligible key.
    pub fn authorize<'a>(
        &self,
        signers: &RoleLists<PublicKey>,
        mut policy_at: impl FnMut(Address) -> PolicyRef<'a>,
        enabled: SchemeSet,
        unsafe_schemes: &[SignatureScheme],
    ) -> Result<Delay, SignerError> {
        let sender = policy_at(self.sender);
        signers.authorize(
            self.payload.action(),
            (self.sender, sender),
            || {
                sender
                    .guardian()
                    .map(|address| (address, policy_at(address)))
            },
            enabled,
            unsafe_schemes,
        )
    }

    /// The transaction hash and signing digest. The network comes from the caller.
    pub fn action_hash(&self, network: NetworkId) -> TxHash {
        let mut input = network.encode();
        self.encode_to(&mut input);
        TxHash(LedgerHasher::hash(POLICY_ACTION_HASH_TAG, &input))
    }
}

impl Encode for PolicyBody {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.version.encode_to(out);
        self.sender.encode_to(out);
        self.nonce.encode_to(out);
        self.price.encode_to(out);
        self.priority.encode_to(out);
        self.payload.encode_to(out);
        encode_option(self.metadata.as_ref(), out);
    }
}

impl Decode for PolicyBody {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            version: TransactionVersion::decode_from(reader)?,
            sender: Address::decode_from(reader)?,
            nonce: Nonce::decode_from(reader)?,
            price: GasPrice::decode_from(reader)?,
            priority: GasPrice::decode_from(reader)?,
            payload: PolicyPayload::decode_from(reader)?,
            metadata: decode_option(reader, "PolicyBody.metadata")?,
        })
    }
}

/// A decoded body that cannot be included under the network's rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyBodyError {
    /// The transfer list has no recipients.
    EmptyTransferList,
    /// At least one listed recipient would receive zero units.
    ZeroTransferAmount,
    /// An alert must be zero or a delay from two hours through two weeks inclusive.
    InvalidAlertLevel,
    /// The proposed policy fails a rule for the sender or the network.
    InvalidPolicy(PolicyError),
}

impl fmt::Display for PolicyBodyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyTransferList => formatter.write_str("a transfer needs a recipient"),
            Self::ZeroTransferAmount => {
                formatter.write_str("every transfer amount must be positive")
            }
            Self::InvalidAlertLevel => formatter.write_str("invalid watcher alert level"),
            Self::InvalidPolicy(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for PolicyBodyError {}

/// The signed copy includes both role lists, sender first. Neither list enters the hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyTransaction {
    pub body: PolicyBody,
    pub authorization: RoleLists<Authorization>,
}

impl PolicyTransaction {
    /// Check the action and all supplied signatures before looking up any accounts.
    /// The submitter and the node each compute the transaction hash with their own network ID.
    /// Success does not authorize inclusion. Required counts depend on the policy in force.
    ///
    /// # Errors
    ///
    /// Returns a body error or the first failing entry, with its action and role list position.
    pub fn verify_stateless(
        &self,
        network: NetworkId,
        enabled: SchemeSet,
    ) -> Result<TxHash, PolicyTransactionError> {
        self.body
            .check(enabled)
            .map_err(PolicyTransactionError::Body)?;
        let tx_hash = self.body.action_hash(network);
        self.authorization
            .verify_signatures(&tx_hash, enabled)
            .map_err(|error| PolicyTransactionError::Signatures {
                action: self.body.payload.action(),
                error,
            })?;
        Ok(tx_hash)
    }
}

impl Encode for PolicyTransaction {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.body.encode_to(out);
        self.authorization.encode_to(out);
    }
}

impl Decode for PolicyTransaction {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let body = PolicyBody::decode_from(reader)?;
        let authorization = RoleLists::decode_from(reader).map_err(|error| match error {
            DecodeError::InvalidRoleList(error) => DecodeError::InvalidPolicySignatures {
                action: body.payload.action(),
                error,
            },
            other => other,
        })?;
        Ok(Self {
            body,
            authorization,
        })
    }
}

/// A policy transaction rejected before reading account state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyTransactionError {
    /// The decoded action violates a stateless rule.
    Body(PolicyBodyError),
    /// The action determines whether a sender position identifies an owner or a watcher.
    Signatures {
        action: PolicyAction,
        error: RoleListError,
    },
}

impl fmt::Display for PolicyTransactionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Body(error) => error.fmt(formatter),
            Self::Signatures { action, error } => write!(formatter, "{error} for {action}"),
        }
    }
}

impl std::error::Error for PolicyTransactionError {}

#[cfg(test)]
#[path = "policy_transaction_test.rs"]
mod policy_transaction_test;
