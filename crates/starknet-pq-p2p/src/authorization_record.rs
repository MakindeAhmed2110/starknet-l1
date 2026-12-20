//! The record of a transaction in fast sync (design §8.2): what a node needs, beyond the block
//! and its own state, to know which keys signed. Signatures are not kept; a record says which
//! keys of the account's policy signed, a bit per key, and the proof of the checkpoint
//! covers the entries those bits give (design §8.3).
//!
//! Nothing here verifies anything. Whether the keys a record names are enough is execution's
//! check; whether they did sign is the proof's, on the entries.
//!
//! The bits of a record are read under the policies in force at the transaction's point in its
//! block: the account's for the owner's keys, its guardian's for the guardian's. Only
//! execution has the state there. It maps the listed keys to logical positions
//! and returns the key hashes ([`crate::tx_execution::ResolvedSigners`]). A node keeps the bits of every
//! transaction of each block of its current chain ([`SignerKeys`], table
//! `block_signer_keys`): what the record of a transaction it verified is made of, and what a
//! record it is given is checked against.

use core::fmt;

use starknet_pq_ledger_core::{
    Decode, DecodeError, Encode, KeyHash, MAX_GUARDIAN_SIGNATURES, MAX_LOGICAL_KEYS, PolicyRef,
    PublicKey, Reader, RoleLists, TxHash,
};

use crate::transaction::{SignatureScheme, Transaction};
use crate::tx_execution::Signers;
use starknet_pq_authorization_proof::AuthorizationEntry;

/// Keys of one policy, bit `i` for the logical key at index `i`. Encoded as a `u16`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct KeyBits(u16);

impl KeyBits {
    /// No key.
    pub const NONE: Self = Self(0);

    /// The keys `bits` name. `None` with a bit at or past [`MAX_LOGICAL_KEYS`].
    pub const fn from_bits(bits: u16) -> Option<Self> {
        if bits >> MAX_LOGICAL_KEYS == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    /// The bits [`Self::from_bits`] takes.
    pub const fn to_bits(self) -> u16 {
        self.0
    }

    /// Whether no bit is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The number of keys the bits name.
    pub const fn num_keys(self) -> u32 {
        self.0.count_ones()
    }

    /// Resolve an already authorized role, one bit per key. `None` where the bits
    /// cannot name every key. Never truncate a list or a position.
    pub(crate) fn for_role(keys: &[PublicKey], policy: PolicyRef<'_>) -> Option<Self> {
        let mut bits = Self::NONE;
        for key in keys {
            let index = match policy {
                PolicyRef::Initial => 0,
                PolicyRef::Stored(policy) => policy
                    .keys()
                    .iter()
                    .position(|logical| logical.slots().any(|slot| slot == key))?,
            };
            let Self(bit) = Self::from_bits(1u16.checked_shl(u32::try_from(index).ok()?)?)?;
            if bits.0 & bit != 0 {
                return None;
            }
            bits.0 |= bit;
        }
        Some(bits)
    }
}

impl Encode for KeyBits {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0.to_le_bytes());
    }
}

impl Decode for KeyBits {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Self::from_bits(reader.read_u16()?).ok_or(DecodeError::Invalid {
            type_name: "KeyBits",
            reason: "a bit past the last logical key",
        })
    }
}

/// The keys that signed one transaction of a block, as bits under the policies in force at
/// the transaction's point in that block: what execution found there. The same transaction
/// in another block may have other bits, since the policies in force may differ.
///
/// Encoded as the owner's bits, then the guardian's. Two empty masks mean the
/// copy requires native verification. No authorized action has zero signers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct SignerKeys {
    /// Sender positions, empty when the selected row requires only the guardian.
    pub owner_keys: KeyBits,
    /// The keys of the policy in force of the account's guardian that signed; empty when the
    /// guardian is not required.
    pub custody_keys: KeyBits,
}

impl SignerKeys {
    pub(crate) fn for_signers(
        signers: &Signers,
        sender: PolicyRef<'_>,
        guardian: PolicyRef<'_>,
    ) -> Self {
        match (
            KeyBits::for_role(signers.sender(), sender),
            KeyBits::for_role(signers.guardian(), guardian),
        ) {
            (Some(owner_keys), Some(custody_keys)) => Self {
                owner_keys,
                custody_keys,
            },
            _ => Self::default(),
        }
    }

    fn representable(self) -> bool {
        !self.owner_keys.is_empty() || !self.custody_keys.is_empty()
    }
}

impl Encode for SignerKeys {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.owner_keys.encode_to(out);
        self.custody_keys.encode_to(out);
    }
}

impl Decode for SignerKeys {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            owner_keys: KeyBits::decode_from(reader)?,
            custody_keys: KeyBits::decode_from(reader)?,
        })
    }
}

/// What a node keeps of one transaction's authorization in fast sync (design §8.2).
///
/// Encoded as one byte, then the key bits it says follow:
///
/// | First byte | Then | Meaning |
/// |---|---|---|
/// | 0 | nothing | not covered |
/// | 1 | the owner's bits | covered, signed by the account's keys alone |
/// | 2 | the owner's bits, then the custodian's | covered, signed with the guardian: co-signed, or by the guardian alone, a recovery, whose owner's bits are empty |
///
/// A record of tag 2 whose custodian bits are empty is refused: that is the record of one the
/// owner signs alone, which has its own encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthorizationRecord {
    /// A signature scheme exceeds proof coverage.
    /// Fetch the complete transaction and verify every signature directly.
    NotCovered,
    /// The proof covers every signature of the transaction.
    Covered {
        /// The keys of the account's policy in force that signed; empty for a recovery,
        /// which the guardian signs alone.
        owner_keys: KeyBits,
        /// The keys of the policy in force of the account's guardian that signed; empty
        /// when the owner signs alone.
        custody_keys: KeyBits,
    },
}

impl Encode for AuthorizationRecord {
    fn encode_to(&self, out: &mut Vec<u8>) {
        match self {
            Self::NotCovered => out.push(NOT_COVERED_TAG),
            Self::Covered {
                owner_keys,
                custody_keys,
            } if custody_keys.is_empty() => {
                out.push(OWNER_ONLY_TAG);
                owner_keys.encode_to(out);
            }
            Self::Covered {
                owner_keys,
                custody_keys,
            } => {
                out.push(CO_SIGNED_TAG);
                owner_keys.encode_to(out);
                custody_keys.encode_to(out);
            }
        }
    }
}

impl Decode for AuthorizationRecord {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match reader.read_u8()? {
            NOT_COVERED_TAG => Ok(Self::NotCovered),
            OWNER_ONLY_TAG => Ok(Self::Covered {
                owner_keys: KeyBits::decode_from(reader)?,
                custody_keys: KeyBits::NONE,
            }),
            CO_SIGNED_TAG => {
                let owner_keys = KeyBits::decode_from(reader)?;
                let custody_keys = KeyBits::decode_from(reader)?;
                if custody_keys.is_empty() {
                    return Err(DecodeError::Empty {
                        type_name: "AuthorizationRecord.custody_keys",
                    });
                }
                Ok(Self::Covered {
                    owner_keys,
                    custody_keys,
                })
            }
            tag => Err(DecodeError::UnknownTag {
                type_name: "AuthorizationRecord",
                tag,
            }),
        }
    }
}

const NOT_COVERED_TAG: u8 = 0;
const OWNER_ONLY_TAG: u8 = 1;
const CO_SIGNED_TAG: u8 = 2;

/// The keys a covered record says signed a transaction, as their hashes: what execution
/// checks against the policies, and what the proof must cover ([`Self::entries`]).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct RecordSigners {
    /// The account's keys that signed, in signed list order.
    pub owner: Vec<KeyHash>,
    /// The guardian's keys that signed, in signed list order.
    pub custodian: Vec<KeyHash>,
}

impl Encode for RecordSigners {
    /// The number of the owner's keys in one byte and their hashes, then the same for the
    /// custodian's.
    fn encode_to(&self, out: &mut Vec<u8>) {
        for key_hashes in [&self.owner, &self.custodian] {
            let num_keys = u8::try_from(key_hashes.len())
                .expect("the keys of one policy that signed: at most MAX_LOGICAL_KEYS, a byte");
            out.push(num_keys);
            for key_hash in key_hashes {
                key_hash.encode_to(out);
            }
        }
    }
}

impl Decode for RecordSigners {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let mut read_key_hashes = |type_name, cap: u16| {
            let num_keys = reader.read_u8()?;
            if usize::from(num_keys) > usize::from(cap) {
                return Err(DecodeError::LengthOverCap {
                    type_name,
                    len: u64::from(num_keys),
                    cap: usize::from(cap),
                });
            }
            (0..num_keys)
                .map(|_| KeyHash::decode_from(reader))
                .collect::<Result<Vec<KeyHash>, DecodeError>>()
        };
        Ok(Self {
            owner: read_key_hashes("RecordSigners.owner", MAX_LOGICAL_KEYS)?,
            custodian: read_key_hashes("RecordSigners.custodian", MAX_GUARDIAN_SIGNATURES)?,
        })
    }
}

impl RecordSigners {
    /// Hash every key in signed list order.
    pub fn of_signatures<T: AsRef<PublicKey>>(keys: &RoleLists<T>) -> Self {
        let hashes = |list: &[T]| list.iter().map(|entry| entry.as_ref().key_hash()).collect();
        Self {
            owner: hashes(keys.sender()),
            custodian: hashes(keys.guardian()),
        }
    }

    /// Hash the signed copy's keys without copying them out of the authorization.
    pub fn of_transaction(transaction: &Transaction) -> Self {
        Self::of_signatures(&transaction.authorization)
    }

    /// The entries the proof must cover for the transaction `tx_hash`: one per key, the
    /// account's first, each in signed list order (design §8.3 step 4).
    pub fn entries(&self, tx_hash: TxHash) -> impl Iterator<Item = AuthorizationEntry> + '_ {
        self.owner
            .iter()
            .chain(&self.custodian)
            .map(move |key_hash| AuthorizationEntry {
                tx_hash,
                key_hash: *key_hash,
            })
    }
}

/// A covered record whose bits are not those of the keys that signed its transaction, which
/// are `signer_keys`: the keys the block's transaction list names, as bits under the policies
/// in force at the transaction's point, as executing the block found them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotTheSigners {
    pub signer_keys: SignerKeys,
}

impl fmt::Display for NotTheSigners {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the record does not name the listed keys: the account's bits are {:#014b} and \
             the custodian's {:#014b}",
            self.signer_keys.owner_keys.to_bits(),
            self.signer_keys.custody_keys.to_bits()
        )
    }
}

impl std::error::Error for NotTheSigners {}

/// The record of `transaction`, whose signatures the node verified, in a block where the
/// keys that signed it are `signer_keys` under the policies in force at its point (design
/// §8.2): covered, with those bits, where they name a key and `is_proven_scheme` says that a
/// proof covers signatures of the scheme of each signature it carries, the owner's and the
/// custodian's; not covered otherwise.
pub fn record_of(
    transaction: &Transaction,
    signer_keys: SignerKeys,
    is_proven_scheme: impl Fn(SignatureScheme) -> bool,
) -> AuthorizationRecord {
    let is_covered = signer_keys.representable()
        && transaction
            .authorization
            .entries()
            .all(|(_, signature)| is_proven_scheme(signature.scheme()));
    if !is_covered {
        return AuthorizationRecord::NotCovered;
    }
    AuthorizationRecord::Covered {
        owner_keys: signer_keys.owner_keys,
        custody_keys: signer_keys.custody_keys,
    }
}

/// Checks `record`, a record the node is given for a transaction of a block, against
/// `signer_keys`, the keys the block's list names for the transaction as executing the block
/// found them: a covered record names exactly those keys. A record that is not covered names
/// none and passes.
///
/// # Errors
///
/// [`NotTheSigners`] for a covered record with other bits.
pub fn check_record(
    record: AuthorizationRecord,
    signer_keys: SignerKeys,
) -> Result<(), NotTheSigners> {
    match record {
        AuthorizationRecord::NotCovered => Ok(()),
        AuthorizationRecord::Covered {
            owner_keys,
            custody_keys,
        } if signer_keys.representable()
            && owner_keys == signer_keys.owner_keys
            && custody_keys == signer_keys.custody_keys =>
        {
            Ok(())
        }
        AuthorizationRecord::Covered { .. } => Err(NotTheSigners { signer_keys }),
    }
}

/// The entries a proof must cover for the transaction `tx_hash`, whose record is `record` and
/// which `signers` signed (design §8.3): none for a record that is not covered, and for a
/// covered one the transaction's hash with the hash of each of `signers`. The caller has
/// `signers` be the keys the block's transaction list names, whose bits under the policies in
/// force the record was checked against ([`check_record`]).
pub fn covered_entries(
    tx_hash: TxHash,
    record: AuthorizationRecord,
    signers: &RecordSigners,
) -> Vec<AuthorizationEntry> {
    match record {
        AuthorizationRecord::NotCovered => Vec::new(),
        AuthorizationRecord::Covered { .. } => signers.entries(tx_hash).collect(),
    }
}

#[cfg(test)]
#[path = "authorization_record_test.rs"]
mod authorization_record_test;
