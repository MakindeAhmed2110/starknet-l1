//! A transaction decoded for people to read: its fields, the sizes of its parts, and whether
//! its signatures verify. The wallet's tests read a signed transaction back through it.
//!
//! The names of the actions and of the signer sets are the node API's (`spq_getBlock`), and
//! what an action does not carry is `None`, as it is `null` there.

use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountDeclaration, AccountDefinition, Action, Authorization, DecodeError, DefinitionChange,
    RecoveryDelay, TransactionBody, decode_exact,
};
use serde::{Deserialize, Serialize};

use crate::hex_bytes::to_hex;

/// A decoded transaction. Amounts are decimal strings, hashes, addresses and keys `0x` hex.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransactionView {
    /// The hash of the body under the action's tag.
    pub hash: String,
    /// The number of the body's format.
    pub version: u8,
    /// The id of the network the transaction is for.
    pub network: u64,
    /// The account that pays.
    pub sender: String,
    /// The sender's nonce the action uses.
    pub nonce: u64,
    /// The most the action pays per unit of gas.
    pub price: String,
    /// The most of `price` per unit of gas that goes to the producer.
    pub priority: String,
    /// Who signs: `owner`, `both` (the owner and the guardian) or `guardian`.
    pub signer_set: String,
    /// What the action does: `transfers`, `change_definition` or `alert`.
    pub action: &'static str,
    /// The transfers of an action of transfers, in order; empty for any other action.
    pub transfers: Vec<TransferView>,
    /// The fields a definition change sets; `None` for any other action.
    pub change: Option<ChangeView>,
    /// The level an alert sets, 0 to 3; `None` for any other action.
    pub alert_level: Option<u8>,
    /// The declaration an account's first action carries; `None` at any later nonce.
    pub declaration: Option<DeclarationView>,
    /// The owner's signature; `None` for a recovery, which the guardian signs alone.
    pub owner: Option<SignerView>,
    /// The guardian's signature; `None` where the transaction carries none.
    pub custody: Option<SignerView>,
    /// Whether the signatures are good as far as the transaction alone says
    /// (`Transaction::verify_signatures`): each verifies on the hash under its own key, the
    /// guardian's is present exactly when the signer set says so, and the key that signs an
    /// account's first action is one its declaration lists. Whether the key of a later action
    /// is one of the account's is in the node's state, not here.
    pub signatures_verify: bool,
    /// Bytes of the encoded body, without the kind byte.
    pub body_bytes: usize,
    /// Bytes of the whole encoding.
    pub transaction_bytes: usize,
}

/// One transfer of a [`TransactionView`].
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransferView {
    /// The recipient's address.
    pub recipient: String,
    /// The amount, a decimal string.
    pub amount: String,
}

/// The fields of a definition: the keys and their threshold, the three delays, the
/// watchtowers and the guardian. The page sends one back, as the node API's
/// `config.in_force` gives it in camel case, to price a config change against it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DefinitionView {
    /// The hashes of the keys that may sign for the account, in increasing order.
    pub key_hashes: Vec<String>,
    /// How many of those keys must sign.
    pub threshold: u8,
    /// How long a transfer waits, in seconds; 0 for none.
    pub transfer_delay_seconds: u64,
    /// How long a change the owner alone signs waits, in seconds.
    pub owner_delay_seconds: u64,
    /// How long a change the guardian alone signs waits, in seconds; `None` for never.
    pub recovery_delay_seconds: Option<u64>,
    /// The accounts whose alerts make the account's transfers wait longer.
    pub watchtowers: Vec<String>,
    /// The account that co-signs; `None` for none.
    pub guardian: Option<String>,
}

/// The declaration of a [`TransactionView`]: the definition the account starts with, and the
/// salt that with it gives the account's address.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeclarationView {
    /// The address the declaration hashes to. The node takes the action only if it is the
    /// sender.
    pub address: String,
    pub definition: DefinitionView,
    /// The salt, `0x` hex.
    pub salt: String,
    /// Bytes of the encoded declaration.
    pub declaration_bytes: usize,
}

/// The fields a definition change sets; each `None` is a field the change leaves as it is. A
/// field the page leaves out of the JSON it sends is `None` too.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeView {
    pub key_hashes: Option<Vec<String>>,
    pub threshold: Option<u8>,
    pub transfer_delay_seconds: Option<u64>,
    pub owner_delay_seconds: Option<u64>,
    pub recovery_delay: Option<RecoveryChange>,
    pub watchtowers: Option<Vec<String>>,
    pub guardian: Option<GuardianChange>,
}

/// The recovery delay a change sets: `{"after": seconds}`, or `"never"`, which turns recovery
/// off. A plain `null` could not tell "never" from a field the change leaves as it is.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum RecoveryChange {
    After(u64),
    Never,
}

/// What a change does to the guardian: `{"set": address}`, or `"clear"`. A plain `null` could
/// not tell a cleared guardian from a field the change leaves as it is.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum GuardianChange {
    Set(String),
    Clear,
}

/// One signature of a [`TransactionView`].
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SignerView {
    /// The signature scheme, as its standard names it.
    pub scheme: &'static str,
    /// The public key that signed.
    pub public_key: String,
    /// The key's hash: what an account's definition lists.
    pub key_hash: String,
    /// Bytes of the signature.
    pub signature_bytes: usize,
}

/// The transaction `raw` encodes, read for display.
///
/// # Errors
///
/// The [`DecodeError`] of a truncated, non-canonical or over-long encoding: the node refuses
/// such bytes before any rule runs.
pub fn view_transaction(raw: &[u8]) -> Result<TransactionView, DecodeError> {
    let transaction: Transaction = decode_exact(raw)?;
    let signatures_verify = transaction.verify_signatures().is_ok();
    let hash = to_hex(transaction.tx_hash().as_bytes());
    let Transaction::Action {
        body,
        authorization,
    } = transaction;
    // The body's encoding starts with the kind byte, which is the transaction's, not the body's.
    let body_bytes = TransactionBody::Action(body.clone())
        .encoded_len()
        .checked_sub(1)
        .expect("a body's encoding starts with its kind byte");
    let (action, transfers, change, alert_level) = match &body.action {
        Action::Transfers(transfers) => (
            "transfers",
            transfers
                .as_slice()
                .iter()
                .map(|transfer| TransferView {
                    recipient: to_hex(transfer.recipient.as_bytes()),
                    amount: transfer.amount.to_string(),
                })
                .collect(),
            None,
            None,
        ),
        Action::ChangeDefinition(change) => (
            "change_definition",
            Vec::new(),
            Some(change_view(change)),
            None,
        ),
        Action::Alert(level) => ("alert", Vec::new(), None, Some(level.number())),
    };
    Ok(TransactionView {
        hash,
        version: body.version.number(),
        network: body.network.0,
        sender: to_hex(body.sender.as_bytes()),
        nonce: *body.nonce,
        price: body.price.to_string(),
        priority: body.priority.to_string(),
        signer_set: body.signer_set.to_string(),
        action,
        transfers,
        change,
        alert_level,
        declaration: body.declaration.as_ref().map(declaration_view),
        owner: authorization.owner().map(signer_view),
        custody: authorization.custodian().map(signer_view),
        signatures_verify,
        body_bytes,
        transaction_bytes: raw.len(),
    })
}

fn recovery_seconds(delay: RecoveryDelay) -> Option<u64> {
    match delay {
        RecoveryDelay::Never => None,
        RecoveryDelay::After(seconds) => Some(seconds),
    }
}

/// `definition`'s fields, as [`DefinitionView`] shows them.
pub fn definition_view(definition: &AccountDefinition) -> DefinitionView {
    DefinitionView {
        key_hashes: definition
            .key_hashes()
            .iter()
            .map(|key_hash| to_hex(key_hash.as_bytes()))
            .collect(),
        threshold: definition.threshold(),
        transfer_delay_seconds: definition.transfer_delay_seconds(),
        owner_delay_seconds: definition.owner_delay_seconds(),
        recovery_delay_seconds: recovery_seconds(definition.recovery_delay()),
        watchtowers: definition
            .watchtowers()
            .iter()
            .map(|watchtower| to_hex(watchtower.as_bytes()))
            .collect(),
        guardian: definition
            .guardian()
            .map(|guardian| to_hex(guardian.as_bytes())),
    }
}

fn declaration_view(declaration: &AccountDeclaration) -> DeclarationView {
    DeclarationView {
        address: to_hex(declaration.address().as_bytes()),
        definition: definition_view(&declaration.definition),
        salt: to_hex(&declaration.salt.0),
        declaration_bytes: declaration.encoded_len(),
    }
}

pub fn change_view(change: &DefinitionChange) -> ChangeView {
    ChangeView {
        key_hashes: change.key_hashes.as_ref().map(|key_hashes| {
            key_hashes
                .as_slice()
                .iter()
                .map(|key_hash| to_hex(key_hash.as_bytes()))
                .collect()
        }),
        threshold: change.threshold,
        transfer_delay_seconds: change.transfer_delay_seconds,
        owner_delay_seconds: change.owner_delay_seconds,
        recovery_delay: change.recovery_delay.map(|delay| match delay {
            RecoveryDelay::Never => RecoveryChange::Never,
            RecoveryDelay::After(seconds) => RecoveryChange::After(seconds),
        }),
        watchtowers: change.watchtowers.as_ref().map(|watchtowers| {
            watchtowers
                .as_slice()
                .iter()
                .map(|watchtower| to_hex(watchtower.as_bytes()))
                .collect()
        }),
        guardian: change.guardian.map(|guardian| match guardian {
            Some(address) => GuardianChange::Set(to_hex(address.as_bytes())),
            None => GuardianChange::Clear,
        }),
    }
}

fn signer_view(authorization: &Authorization) -> SignerView {
    SignerView {
        scheme: authorization.scheme().name(),
        public_key: to_hex(authorization.public_key().as_bytes()),
        key_hash: to_hex(authorization.public_key().key_hash().as_bytes()),
        signature_bytes: authorization.signature().as_bytes().len(),
    }
}

#[cfg(test)]
#[path = "transaction_view_test.rs"]
mod transaction_view_test;
