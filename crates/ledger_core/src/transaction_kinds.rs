//! The transaction of the account design (`docs/agents/WORKING_DESIGN.md`, item 28; requirement
//! AS-N-09 for the custody route, AS-N-11 to AS-N-13 for alerts): an action an account sends,
//! the one kind there is. It is stored, pooled and listed by a block under its hash, the
//! ledger hash of its body under [`ACTION_HASH_TAG`]. What waits, for how long and what cancels it
//! is item 30 there.
//!
//! [`Transaction`] here is the only transaction there is: what a node carries, stores and
//! applies.

use core::fmt;
#[cfg(feature = "serde")]
use serde::{Serialize, Serializer};

use crate::LedgerHasher;
use crate::account_definition::{DefinitionChange, MAX_DEFINITION_CHANGE_BYTES};
use crate::authorization::{Authorization, AuthorizationError, MAX_AUTHORIZATION_BYTES};
use crate::encoding::{Decode, DecodeError, Encode, Reader, decode_option, encode_option};
use crate::hash::{DIGEST_LEN, DomainTag, LedgerHash};
use crate::metadata::{METADATA_BYTES, Metadata};
use crate::quantities::{GAS_PRICE_BYTES, GasPrice};
use crate::signer_set::{BySignerSet, SignerSet};
use crate::transaction::{
    Address, KeyHash, MAX_RECIPIENTS, NONCE_BYTES, Nonce, TRANSFER_BYTES, Transfers, TxHash,
    have_positive_amounts,
};

/// Domain tag of an action's hash.
pub const ACTION_HASH_TAG: DomainTag = DomainTag::new("SNPQ/TX/ACTION/v0");

/// The version of a transaction's format: what its body's fields are and how they encode. Every
/// body carries it as its first field, so it is the first byte of the encoding and part of the
/// hash that is signed: a signature on a body of one version never authorizes a body of
/// another. A node rejects a version it does not know. A later format adds a variant here; the
/// hash tags keep their `v0`.
///
/// Encoded as one byte, the version's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[repr(u8)]
pub enum TransactionVersion {
    /// The format this module defines: an action's body names its signer set
    /// (`docs/agents/ACCOUNT_TX_DESIGN.md`, part 1) and ends with its optional metadata
    /// (`docs/agents/WORKING_DESIGN.md`, item 36).
    #[default]
    V1 = 1,
}

impl TransactionVersion {
    /// The version's number, its encoding.
    pub const fn number(self) -> u8 {
        self as u8
    }

    /// The version with that number; `None` for a version this code does not know.
    pub const fn from_number(number: u8) -> Option<Self> {
        match number {
            1 => Some(Self::V1),
            _ => None,
        }
    }
}

impl fmt::Display for TransactionVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.number().fmt(formatter)
    }
}

impl Encode for TransactionVersion {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.push(self.number());
    }
}

impl Decode for TransactionVersion {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let tag = reader.read_u8()?;
        Self::from_number(tag).ok_or(DecodeError::UnknownTag {
            type_name: "TransactionVersion",
            tag,
        })
    }
}

#[cfg(feature = "serde")]
/// The version's number.
impl Serialize for TransactionVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.number())
    }
}

/// Which Starknet L1 network a transaction is for: its chain id. It is the peer protocol's
/// network id, the same type: the peer crate re-exports this one, for a node's handshake and
/// its discovery record. Every body carries it next to
/// the version, so it is part of the hash that is signed: a transaction signed for one network
/// is not valid on another, even where the account has the same address and nonce. A node
/// rejects a transaction whose network is not its own.
///
/// Encoded as a `u64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NetworkId(pub u64);

impl Encode for NetworkId {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.0.encode_to(out);
    }
}

impl Decode for NetworkId {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.read_u64().map(Self)
    }
}

/// Bytes of an encoded [`TransactionVersion`].
const VERSION_BYTES: usize = 1;
/// Bytes of an encoded [`NetworkId`].
const NETWORK_BYTES: usize = 8;
/// Bytes of the fixed part of an encoded [`ActionBody`]: the version, the network, the sender,
/// the nonce, the two prices, the signer set
/// and the action's tag.
const ACTION_BODY_FIXED_BYTES: usize =
    VERSION_BYTES + NETWORK_BYTES + DIGEST_LEN + NONCE_BYTES + 2 * GAS_PRICE_BYTES + 1 + 1;
/// Bytes of an encoded [`Transfers`] with [`MAX_RECIPIENTS`] transfers, with its `u8` count.
const MAX_TRANSFERS_BYTES: usize = 1 + MAX_RECIPIENTS * TRANSFER_BYTES;
/// Longest payload of an [`Action`]: the longer of a full transfer list and a definition change.
const MAX_ACTION_PAYLOAD_BYTES: usize = if MAX_TRANSFERS_BYTES > MAX_DEFINITION_CHANGE_BYTES {
    MAX_TRANSFERS_BYTES
} else {
    MAX_DEFINITION_CHANGE_BYTES
};
/// Longest encoded [`ActionBody`], in bytes: fixed fields, the longest action, and the byte that
/// says whether there is metadata with the metadata. Every field is capped, so no body encodes
/// longer.
pub const MAX_ACTION_BODY_BYTES: usize =
    ACTION_BODY_FIXED_BYTES + MAX_ACTION_PAYLOAD_BYTES + 1 + METADATA_BYTES;
/// Longest encoded [`AccountAuthorization`], in bytes: the signer set's byte and the owner's and
/// the guardian's authorizations.
pub const MAX_ACCOUNT_AUTHORIZATION_BYTES: usize = 1 + 2 * MAX_AUTHORIZATION_BYTES;

/// Highest alert level (requirements parameter `MAX_ALERT_LEVEL`): the number of levels above
/// [`AlertLevel::None`].
pub const MAX_ALERT_LEVEL: u8 = 3;

/// An account's alert level (AS-N-11, AS-N-12): what an [`Action::Alert`] sets, and what every
/// account that lists the sender as a watchtower waits on. Level `n` means the network's
/// `ALERT_DELAY[n]`; the sender picks a level, never a duration. The names and their number
/// are placeholders.
///
/// Encoded as one byte, the level's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[repr(u8)]
pub enum AlertLevel {
    /// No alert; the default, and what clears an alert.
    #[default]
    None = 0,
    Low = 1,
    Medium = 2,
    High = 3,
}

impl AlertLevel {
    /// Every level, lowest first.
    pub const ALL: [Self; 4] = [Self::None, Self::Low, Self::Medium, Self::High];

    /// The level's number: 0 for none, up to [`MAX_ALERT_LEVEL`]; the index into the network's
    /// `ALERT_DELAY` table.
    pub const fn number(self) -> u8 {
        self as u8
    }

    /// The level with that number; `None` above [`MAX_ALERT_LEVEL`].
    pub const fn from_number(number: u8) -> Option<Self> {
        match number {
            0 => Some(Self::None),
            1 => Some(Self::Low),
            2 => Some(Self::Medium),
            3 => Some(Self::High),
            _ => None,
        }
    }
}

impl fmt::Display for AlertLevel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.number().fmt(formatter)
    }
}

impl Encode for AlertLevel {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.push(self.number());
    }
}

impl Decode for AlertLevel {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let tag = reader.read_u8()?;
        Self::from_number(tag).ok_or(DecodeError::UnknownTag {
            type_name: "AlertLevel",
            tag,
        })
    }
}

#[cfg(feature = "serde")]
/// The level's number.
impl Serialize for AlertLevel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.number())
    }
}

const ACTION_TRANSFERS: u8 = 0;
const ACTION_CHANGE_DEFINITION: u8 = 1;
const ACTION_ALERT: u8 = 2;

/// What an account's transaction does when it executes: one of the three, never more.
///
/// Encoded as one tag byte (0 transfers, 1 definition change, 2 alert), then the payload.
///
/// As JSON, an object of one field, named for the action (`transfers`, `change_definition` or
/// `alert`), that holds what the action carries: the list of transfers, the fields the change
/// sets, or the alert level's number.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "snake_case")
)]
pub enum Action {
    /// Moves STRK to the recipients, in order.
    Transfers(Transfers),
    /// Changes some fields of the sender's definition; see [`DefinitionChange`].
    ChangeDefinition(DefinitionChange),
    /// Sets the sender's alert level (AS-N-12). Any account may send one; the accounts that
    /// list the sender as a watchtower wait while its alert lasts (AS-N-14). An alert that
    /// raises the level takes effect in the block that includes it. One that lowers it waits
    /// the delay of the sender's current level, whatever the sender's own delay, and one at
    /// the current level is invalid. [`AlertLevel::None`] clears the alert. The
    /// guardian has no part in an alert ([`ActionBodyError::AlertSignedWithCustodian`]).
    Alert(AlertLevel),
}

impl Action {
    const fn tag(&self) -> u8 {
        match self {
            Self::Transfers(_) => ACTION_TRANSFERS,
            Self::ChangeDefinition(_) => ACTION_CHANGE_DEFINITION,
            Self::Alert(_) => ACTION_ALERT,
        }
    }

    /// The payload's encoded length, after the tag.
    fn payload_encoded_len(&self) -> usize {
        match self {
            Self::Transfers(transfers) => 1 + transfers.len() * TRANSFER_BYTES,
            Self::ChangeDefinition(change) => change.encoded_len(),
            Self::Alert(_) => 1,
        }
    }
}

impl Encode for Action {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.push(self.tag());
        match self {
            Self::Transfers(transfers) => transfers.encode_to(out),
            Self::ChangeDefinition(change) => change.encode_to(out),
            Self::Alert(level) => level.encode_to(out),
        }
    }
}

impl Decode for Action {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match reader.read_u8()? {
            ACTION_TRANSFERS => {
                Self::Transfers(Transfers::decode_named(reader, "ActionBody.transfers")?)
            }
            ACTION_CHANGE_DEFINITION => {
                Self::ChangeDefinition(DefinitionChange::decode_from(reader)?)
            }
            ACTION_ALERT => Self::Alert(AlertLevel::decode_from(reader)?),
            tag => {
                return Err(DecodeError::UnknownTag {
                    type_name: "Action",
                    tag,
                });
            }
        })
    }
}

/// What an account signs to send an action. What an action waits for, and what cancels one
/// that waits, is `docs/agents/WORKING_DESIGN.md`, item 30.
///
/// [`Self::check`] holds the rules a body is held to on its own, before any state is read or
/// any signature verified.
///
/// Encoded as its fields in declaration order: the version, the network, the sender, the
/// nonce, the two prices, the signer set as one byte (0 owner, 1 both, 2 guardian), the
/// action, then the metadata as an optional field (one byte, 0 for none and 1 for some, then
/// the [`Metadata`] when there is some).
///
/// As JSON, its fields by name but `network`, which every transaction a node holds shares:
/// `action` is an object of one field, the action's name, that holds what the action carries
/// (see [`Action`]), and `metadata` is `null` for none.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ActionBody {
    /// The format of this body.
    pub version: TransactionVersion,
    /// The network this transaction is for.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub network: NetworkId,
    /// The account that pays, and whose nonce the transaction uses.
    pub sender: Address,
    /// The sender's nonce this transaction expects.
    pub nonce: Nonce,
    /// The most the transaction pays per unit of gas; a block includes it only if its base
    /// price is at most this. The block's base price times the gas is burned.
    pub price: GasPrice,
    /// The most of `price`, per unit of gas, that goes to the block's producer.
    pub priority: GasPrice,
    /// Who signs this action (`docs/agents/ACCOUNT_TX_DESIGN.md`, part 1): the sender's own
    /// keys ([`SignerSet::Owner`]), those and the guardian of the sender's definition beside
    /// them ([`SignerSet::Both`], AS-N-09), or the guardian alone ([`SignerSet::Guardian`]),
    /// which signs a recovery and nothing else ([`Self::check`]). It is part of the hash every
    /// signer signs, so nobody can strip a signature from a transaction, or add one, and keep
    /// it valid: an action's authorization carries the signatures of this set
    /// ([`AccountAuthorization::signer_set`]), which a decoder and
    /// [`Transaction::check_signer_set_matches`] check. An [`Action::Alert`] is signed by the owner
    /// alone.
    pub signer_set: SignerSet,
    pub action: Action,
    /// The sender's metadata, or `None` (`docs/agents/WORKING_DESIGN.md`, item 36). No rule
    /// reads it and no state holds it; it is signed with the body and charged as its bytes.
    /// `Some` of zeros is not `None`.
    pub metadata: Option<Metadata>,
}

impl ActionBody {
    /// The action's hash: the ledger hash under [`ACTION_HASH_TAG`] of the body's encoding. The
    /// authorization is not part of it.
    pub fn action_hash(&self) -> TxHash {
        TxHash(LedgerHasher::hash(ACTION_HASH_TAG, &self.encode()))
    }

    /// Whether the body keeps the rules it is held to on its own, in every state and whoever
    /// signs it:
    ///
    /// - a body the guardian alone signs is a recovery: a config change
    ///   that names the owner's key hashes, the threshold, both or neither, and no other field
    ///   (`docs/agents/ACCOUNT_TX_DESIGN.md`, 6.2);
    /// - an alert is not signed with the custodian;
    /// - every transfer moves a positive amount (the Amount rule).
    ///
    /// The version and the limits of every list are the type's. That the network is the
    /// node's own is the node's to check, and so is everything that reads the state.
    ///
    /// # Errors
    ///
    /// The first rule broken, in the order above.
    pub fn check(&self) -> Result<(), ActionBodyError> {
        if self.signer_set == SignerSet::Guardian {
            check_recovery(self)?;
        }
        match &self.action {
            Action::Alert(_) if self.signed_with_custodian() => {
                Err(ActionBodyError::AlertSignedWithCustodian)
            }
            Action::Transfers(transfers) if !have_positive_amounts(transfers.as_slice()) => {
                Err(ActionBodyError::NonPositiveAmount)
            }
            Action::Transfers(_) | Action::ChangeDefinition(_) | Action::Alert(_) => Ok(()),
        }
    }

    /// Whether the guardian signs this action beside the sender: the signer set is
    /// [`SignerSet::Both`]. The rules of today read it where the body had a flag.
    pub fn signed_with_custodian(&self) -> bool {
        self.signer_set == SignerSet::Both
    }

    /// The length of the body's canonical encoding, in bytes, computed without encoding it.
    pub fn encoded_len(&self) -> usize {
        ACTION_BODY_FIXED_BYTES
            + self.action.payload_encoded_len()
            + 1
            + self.metadata.map_or(0, |_| METADATA_BYTES)
    }
}

impl Encode for ActionBody {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.version.encode_to(out);
        self.network.encode_to(out);
        self.sender.encode_to(out);
        self.nonce.encode_to(out);
        self.price.encode_to(out);
        self.priority.encode_to(out);
        self.signer_set.encode_to(out);
        self.action.encode_to(out);
        encode_option(self.metadata.as_ref(), out);
    }
}

impl Decode for ActionBody {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let version = TransactionVersion::decode_from(reader)?;
        let network = NetworkId::decode_from(reader)?;
        let sender = Address::decode_from(reader)?;
        let nonce = Nonce::decode_from(reader)?;
        let price = GasPrice::decode_from(reader)?;
        let priority = GasPrice::decode_from(reader)?;
        let signer_set = SignerSet::decode_from(reader)?;
        Ok(Self {
            version,
            network,
            sender,
            nonce,
            price,
            priority,
            signer_set,
            action: Action::decode_from(reader)?,
            metadata: decode_option(reader, "ActionBody.metadata")?,
        })
    }
}

/// Why an action's body is invalid on its own, in every state and whoever signs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionBodyError {
    /// The guardian alone signs a body that is not a config change: it signs only a recovery
    /// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 6.2).
    GuardianSignsOnlyChanges,
    /// A recovery names a field of the config other than the owner's key hashes and
    /// threshold: the guardian, a delay or the watchtowers, which only the owner changes.
    RecoveryChangesOtherFields,
    /// An alert whose body says it is signed with the custodian. The guardian has no
    /// part in an alert: the account's keys alone send one.
    AlertSignedWithCustodian,
    /// A transfer of the body moves nothing (the Amount rule).
    NonPositiveAmount,
}

impl fmt::Display for ActionBodyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GuardianSignsOnlyChanges => formatter
                .write_str("an action other than a config change that the guardian alone signs"),
            Self::RecoveryChangesOtherFields => formatter.write_str(
                "a recovery that changes more than the owner's key hashes and threshold",
            ),
            Self::AlertSignedWithCustodian => {
                formatter.write_str("an alert that is signed with the custodian")
            }
            Self::NonPositiveAmount => formatter.write_str("a transfer of no amount"),
        }
    }
}

impl std::error::Error for ActionBodyError {}

/// The rules of a body that `body.signer_set` says the guardian alone signs, in the order
/// [`ActionBody::check`] lists them.
fn check_recovery(body: &ActionBody) -> Result<(), ActionBodyError> {
    let Action::ChangeDefinition(change) = &body.action else {
        return Err(ActionBodyError::GuardianSignsOnlyChanges);
    };
    if !change.names_owner_keys_alone() {
        return Err(ActionBodyError::RecoveryChangesOtherFields);
    }
    Ok(())
}

/// Who authorizes an action: the signatures of the signer set its body names
/// (`docs/agents/ACCOUNT_TX_DESIGN.md`, part 1), each on the body's hash. The guardian is not
/// named here: the account's config names it.
///
/// Encoded as the signer set's byte ([`SignerSet`]), then the owner's authorization when the
/// set has the owner's, then the guardian's when it has the guardian's. A transaction whose
/// authorization is not of its body's signer set does not decode.
pub type AccountAuthorization = BySignerSet<Authorization>;

impl AccountAuthorization {
    /// The length of the encoding, in bytes, computed without encoding it: the signer set's
    /// byte and each authorization. At most [`MAX_ACCOUNT_AUTHORIZATION_BYTES`].
    pub fn encoded_len(&self) -> usize {
        1 + self.iter().map(Authorization::encoded_len).sum::<usize>()
    }
}

/// Why a transaction's authorizations do not authorize it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyError {
    /// An authorization fails for the account it must come from.
    Authorization(AuthorizationError),
    /// An action's body names `signer_set`, and its authorization carries the signatures of
    /// `authorization_signer_set`, another set. Only an authorization built in memory can:
    /// one of another set does not decode.
    SignerSetMismatch {
        signer_set: SignerSet,
        authorization_signer_set: SignerSet,
    },
}

impl fmt::Display for VerifyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Authorization(error) => error.fmt(formatter),
            Self::SignerSetMismatch {
                signer_set,
                authorization_signer_set,
            } => write!(
                formatter,
                "the body names the signer set {signer_set}, and the authorization is of the \
                 signer set {authorization_signer_set}"
            ),
        }
    }
}

impl std::error::Error for VerifyError {}

impl From<AuthorizationError> for VerifyError {
    fn from(error: AuthorizationError) -> Self {
        Self::Authorization(error)
    }
}

/// The body of a transaction, without its authorization: what the transaction's
/// hash covers, what a block commits to and what executing the transaction reads. A node holds
/// a transaction as its body alone where a proof stands for its authorization.
///
/// Encoded as the action's body, with nothing before it: the transaction's encoding up to its
/// authorization. Its hash under [`ACTION_HASH_TAG`] is the transaction's.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TransactionBody {
    /// The body of an action. Boxed to bound the enum size.
    Action(Box<ActionBody>),
}

impl TransactionBody {
    /// Longest encoding of a body, in bytes: the longest action body.
    pub const MAX_ENCODED_BYTES: usize = MAX_ACTION_BODY_BYTES;

    /// The hash of the transaction with this body: the hash of its encoding under
    /// [`ACTION_HASH_TAG`].
    pub fn tx_hash(&self) -> TxHash {
        match self {
            Self::Action(body) => body.action_hash(),
        }
    }

    /// The network the transaction is for.
    pub const fn network(&self) -> NetworkId {
        match self {
            Self::Action(body) => body.network,
        }
    }

    /// The length of the encoding, in bytes, computed without encoding it.
    pub fn encoded_len(&self) -> usize {
        match self {
            Self::Action(body) => body.encoded_len(),
        }
    }

    /// The body of the action: the one kind there is.
    pub fn action_body(&self) -> &ActionBody {
        match self {
            Self::Action(body) => body,
        }
    }
}

impl Encode for TransactionBody {
    fn encode_to(&self, out: &mut Vec<u8>) {
        match self {
            Self::Action(body) => body.encode_to(out),
        }
    }
}

impl Decode for TransactionBody {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self::Action(Box::new(ActionBody::decode_from(reader)?)))
    }
}

/// A transaction of the account design: an action, the one kind there is.
///
/// Identified by [`Self::tx_hash`], the hash of its body under [`ACTION_HASH_TAG`], never by the
/// authorization. The derived equality compares the whole value, authorization included, so
/// two authorizations of one body are unequal values of the same transaction: key maps and
/// deduplication on the hash.
///
/// Encoded as the body, then the authorization, with no framing before or between them: the
/// body's first byte, its version, says what follows. An action whose authorization is of another
/// signer set than its body names does not decode.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Transaction {
    /// An account's action. The body is boxed to bound the enum size.
    Action {
        body: Box<ActionBody>,
        authorization: AccountAuthorization,
    },
}

impl Transaction {
    /// Longest encoding, in bytes: the longest action body and the longest authorization.
    pub const MAX_ENCODED_BYTES: usize = MAX_ACTION_BODY_BYTES + MAX_ACCOUNT_AUTHORIZATION_BYTES;

    /// The hash the transaction is identified by: its body's hash under [`ACTION_HASH_TAG`].
    pub fn tx_hash(&self) -> TxHash {
        match self {
            Self::Action { body, .. } => body.action_hash(),
        }
    }

    /// The transaction's body, without its authorization. Its hash is [`Self::tx_hash`].
    pub fn body(&self) -> TransactionBody {
        match self {
            Self::Action { body, .. } => TransactionBody::Action(body.clone()),
        }
    }

    /// The transaction's body, with its authorization dropped.
    pub fn into_body(self) -> TransactionBody {
        match self {
            Self::Action { body, .. } => TransactionBody::Action(body),
        }
    }

    /// The account the body names as the one whose definition authorizes the transaction: the
    /// sender of the action.
    pub fn sender(&self) -> Address {
        self.action_body().sender
    }

    /// The sender's nonce the action expects.
    pub fn nonce(&self) -> Nonce {
        self.action_body().nonce
    }

    /// The network the transaction is for.
    pub const fn network(&self) -> NetworkId {
        match self {
            Self::Action { body, .. } => body.network,
        }
    }

    /// The body of the action: the one kind there is.
    pub fn action_body(&self) -> &ActionBody {
        match self {
            Self::Action { body, .. } => body,
        }
    }

    /// The length of the encoding, in bytes, computed without encoding it: the body and the
    /// authorization. At most [`Self::MAX_ENCODED_BYTES`].
    pub fn encoded_len(&self) -> usize {
        match self {
            Self::Action {
                body,
                authorization,
            } => body.encoded_len() + authorization.encoded_len(),
        }
    }

    /// The authorization of the action: the signatures of the signer set its body names.
    pub fn account_authorization(&self) -> &AccountAuthorization {
        match self {
            Self::Action { authorization, .. } => authorization,
        }
    }

    /// How many signatures the transaction carries: 1 for an action the owner or the guardian
    /// signs alone, 2 for one both sign. Not how many the state asks for, which is what gas
    /// charges ([`num_required_signatures`](crate::num_required_signatures)).
    pub fn num_signatures(&self) -> usize {
        self.account_authorization().iter().count()
    }

    /// The authorization, when it is the only signature the transaction carries: the owner's
    /// alone or the guardian's alone. `None` for an action both sign. This is the one
    /// definition of a transaction that carries exactly one signature.
    pub fn sole_signature(&self) -> Option<&Authorization> {
        match self.account_authorization() {
            AccountAuthorization::Owner(sole) | AccountAuthorization::Guardian(sole) => Some(sole),
            AccountAuthorization::Both { .. } => None,
        }
    }

    /// The hashes of the keys of the signatures the transaction carries, which this does not
    /// verify: for a transaction whose signatures were verified before it was kept. It is
    /// what [`Self::verify_signatures`] returns when they verify.
    pub fn signer_key_hashes(&self) -> SignerKeyHashes {
        let authorization = self.account_authorization();
        SignerKeyHashes {
            owner: authorization
                .owner()
                .map(|owner| owner.public_key().key_hash()),
            custodian: authorization
                .custodian()
                .map(|custodian| custodian.public_key().key_hash()),
        }
    }

    /// Checks that the authorization matches the signer set named in the body.
    /// Decoding enforces this already. A transaction built in memory can still mismatch.
    /// Execution checks key membership and thresholds against the config in force.
    ///
    /// # Errors
    ///
    /// Returns a signer set mismatch if the authorization differs from the body.
    pub fn check_signer_set_matches(&self) -> Result<(), VerifyError> {
        match self {
            Self::Action {
                body,
                authorization,
            } => check_signer_set(authorization, body.signer_set),
        }
    }

    /// Checks the signer set, then verifies each signature over [`Self::tx_hash`] under
    /// its own key. Execution checks the returned key hashes against the configs and
    /// thresholds in force at this transaction's position in the block.
    ///
    /// # Errors
    ///
    /// Returns the error from [`Self::check_signer_set_matches`] on a mismatch, or
    /// [`VerifyError::Authorization`] if a signature fails. The owner's is checked first
    /// when both sign.
    pub fn verify_signatures(&self) -> Result<SignerKeyHashes, VerifyError> {
        self.check_signer_set_matches()?;
        let tx_hash = self.tx_hash();
        for authorization in self.account_authorization().iter() {
            authorization.verify_tx_signature(&tx_hash)?;
        }
        Ok(self.signer_key_hashes())
    }
}

impl Encode for Transaction {
    fn encode_to(&self, out: &mut Vec<u8>) {
        match self {
            Self::Action {
                body,
                authorization,
            } => {
                body.encode_to(out);
                authorization.encode_to(out);
            }
        }
    }
}

impl Decode for Transaction {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let body = Box::new(ActionBody::decode_from(reader)?);
        let authorization = AccountAuthorization::decode_from(reader)?;
        if authorization.signer_set() != body.signer_set {
            return Err(DecodeError::Invalid {
                type_name: "Transaction",
                reason: "an action's authorization carries the signatures of the signer set \
                         its body names",
            });
        }
        Ok(Self::Action {
            body,
            authorization,
        })
    }
}

/// The hashes of the keys whose signatures a transaction carries
/// ([`PublicKey::key_hash`](crate::PublicKey::key_hash)): the owner's, then the
/// guardian's. What execution compares with the definitions in the state, where it checks that
/// each is a key of the definition it signs under and that they meet its threshold. The default
/// value, with neither, is no transaction's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SignerKeyHashes {
    /// The hash of the owner authorization's key; `None` for a recovery, which the guardian
    /// signs alone.
    pub owner: Option<KeyHash>,
    /// The hash of the custody authorization's key; `None` for a transaction the owner signs
    /// alone.
    pub custodian: Option<KeyHash>,
}

/// Whether `authorization` carries the signatures of `signer_set`, the set an action's body
/// names.
fn check_signer_set(
    authorization: &AccountAuthorization,
    signer_set: SignerSet,
) -> Result<(), VerifyError> {
    let authorization_signer_set = authorization.signer_set();
    if authorization_signer_set != signer_set {
        return Err(VerifyError::SignerSetMismatch {
            signer_set,
            authorization_signer_set,
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "transaction_kinds_test.rs"]
mod transaction_kinds_test;
