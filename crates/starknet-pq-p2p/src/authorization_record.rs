//! The record of a transaction in fast sync (design §8.2): what a node needs, beyond the block
//! and its own state, to know which keys signed. Signatures are not kept; a record says which
//! keys of the account's definition signed, a bit per key, and the proof of the checkpoint
//! covers the entries those bits give (design §8.3).
//!
//! Nothing here verifies anything. Whether the keys a record names are enough is execution's
//! check; whether they did sign is the proof's, on the entries.
//!
//! The bits of a record are read under the configs in force at the transaction's point in its
//! block: the account's for the owner's keys, its guardian's for the guardian's. Only
//! execution has the state there, so execution is what turns key hashes into bits and bits
//! into key hashes ([`crate::tx_execution::ResolvedSigners`]). A node keeps the bits of every
//! transaction of each block of its current chain ([`SignerKeys`], table
//! `block_signer_keys`): what the record of a transaction it verified is made of, and what a
//! record it is given is checked against.

use core::fmt;

use ledger_core::{
    AccountDefinition, Decode, DecodeError, Encode, KeyHash, MAX_KEYS, Reader, TxHash,
};

use crate::transaction::{SignatureScheme, SignerKeyHashes, Transaction};
use crate::tx_execution::Signers;
use starknet_pq_authorization_proof::AuthorizationEntry;

// One byte holds a bit per key of any definition.
const KEY_BITS: usize = u8::BITS as usize;
const _: () = assert!(MAX_KEYS <= KEY_BITS);

/// Which keys of an account's definition signed a transaction: bit `i` is set if the key at
/// index `i` of the definition's key hashes signed. The definition is not part of it: the same
/// bits name other keys under another definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct KeyBits(u8);

impl KeyBits {
    /// No key.
    pub const NONE: Self = Self(0);

    /// The bits as one byte, bit `i` of the byte for the key at index `i`.
    pub const fn from_byte(byte: u8) -> Self {
        Self(byte)
    }

    /// The byte [`Self::from_byte`] takes.
    pub const fn to_byte(self) -> u8 {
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

    /// The hashes of the keys the bits name under `definition`, in the definition's order.
    ///
    /// # Errors
    ///
    /// [`KeyBitOutOfRange`] for the lowest set bit past the definition's last key.
    pub fn key_hashes(
        self,
        definition: &AccountDefinition,
    ) -> Result<Vec<KeyHash>, KeyBitOutOfRange> {
        let key_hashes = definition.key_hashes();
        let mut named = Vec::with_capacity(
            usize::try_from(self.num_keys()).expect("a byte names at most eight keys"),
        );
        for index in 0..KEY_BITS {
            if self.0 & (1 << index) == 0 {
                continue;
            }
            let key_hash = key_hashes.get(index).ok_or(KeyBitOutOfRange {
                index,
                num_keys: key_hashes.len(),
            })?;
            named.push(*key_hash);
        }
        Ok(named)
    }

    /// The bits that name `key_hashes` under `definition`.
    ///
    /// # Errors
    ///
    /// The first of `key_hashes` that is no key of `definition`.
    pub fn naming(key_hashes: &[KeyHash], definition: &AccountDefinition) -> Result<Self, KeyHash> {
        let mut bits = 0u8;
        for key_hash in key_hashes {
            let index = definition
                .key_hashes()
                .iter()
                .position(|definition_key_hash| definition_key_hash == key_hash)
                .ok_or(*key_hash)?;
            // A definition has at most `MAX_KEYS` keys, a bit of the byte each (asserted
            // above).
            bits |= 1 << index;
        }
        Ok(Self(bits))
    }
}

/// A [`KeyBits`] names a key the definition does not have: the bit at `index` is set, and the
/// definition has `num_keys` keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBitOutOfRange {
    pub index: usize,
    pub num_keys: usize,
}

impl fmt::Display for KeyBitOutOfRange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the bit of key {} is set, and the definition has {} keys",
            self.index, self.num_keys
        )
    }
}

impl std::error::Error for KeyBitOutOfRange {}

/// The keys that signed one transaction of a block, as bits under the configs in force at
/// the transaction's point in that block: what execution found there. The same transaction
/// in another block may have other bits, since the configs in force may differ.
///
/// Encoded as two bytes: the owner's bits, then the guardian's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct SignerKeys {
    /// The keys of the account's config in force that signed; empty for a recovery, which the
    /// guardian signs alone.
    pub owner_keys: KeyBits,
    /// The keys of the config in force of the account's guardian that signed; empty when the
    /// transaction's signer set is `owner`.
    pub custody_keys: KeyBits,
}

impl Encode for SignerKeys {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&[self.owner_keys.to_byte(), self.custody_keys.to_byte()]);
    }
}

impl Decode for SignerKeys {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            owner_keys: KeyBits::from_byte(reader.read_u8()?),
            custody_keys: KeyBits::from_byte(reader.read_u8()?),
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
/// | 1 | the owner's bits, one byte | covered, signed by the account's keys alone |
/// | 2 | the owner's bits, then the custodian's, one byte each | covered, signed with the guardian: co-signed, or by the guardian alone, a recovery, whose owner's bits are empty |
///
/// A record of tag 2 whose custodian bits are empty is refused: that is the record of one the
/// owner signs alone, which has its own encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthorizationRecord {
    /// The proof does not cover the transaction: one of its signatures is of a scheme the
    /// circuit does not verify. The node fetches it whole and verifies its signatures.
    NotCovered,
    /// The proof covers every signature of the transaction.
    Covered {
        /// The keys of the account's config in force that signed; empty for a recovery,
        /// which the guardian signs alone.
        owner_keys: KeyBits,
        /// The keys of the config in force of the account's guardian that signed; empty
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
                out.extend_from_slice(&[OWNER_ONLY_TAG, owner_keys.to_byte()]);
            }
            Self::Covered {
                owner_keys,
                custody_keys,
            } => {
                out.extend_from_slice(&[
                    CO_SIGNED_TAG,
                    owner_keys.to_byte(),
                    custody_keys.to_byte(),
                ]);
            }
        }
    }
}

impl Decode for AuthorizationRecord {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match reader.read_u8()? {
            NOT_COVERED_TAG => Ok(Self::NotCovered),
            OWNER_ONLY_TAG => Ok(Self::Covered {
                owner_keys: KeyBits::from_byte(reader.read_u8()?),
                custody_keys: KeyBits::NONE,
            }),
            CO_SIGNED_TAG => {
                let owner_keys = KeyBits::from_byte(reader.read_u8()?);
                let custody_keys = KeyBits::from_byte(reader.read_u8()?);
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
/// checks against the definitions, and what the proof must cover ([`Self::entries`]).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct RecordSigners {
    /// The account's keys that signed, in its definition's order.
    pub owner: Vec<KeyHash>,
    /// The guardian's keys that signed, in its definition's order.
    pub custodian: Vec<KeyHash>,
}

impl Encode for RecordSigners {
    /// The number of the owner's keys in one byte and their hashes, then the same for the
    /// custodian's.
    fn encode_to(&self, out: &mut Vec<u8>) {
        for key_hashes in [&self.owner, &self.custodian] {
            let num_keys = u8::try_from(key_hashes.len())
                .expect("the keys of one definition that signed: at most MAX_KEYS, a byte");
            out.push(num_keys);
            for key_hash in key_hashes {
                key_hash.encode_to(out);
            }
        }
    }
}

impl Decode for RecordSigners {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let mut read_key_hashes = |type_name| {
            let num_keys = reader.read_u8()?;
            if usize::from(num_keys) > MAX_KEYS {
                return Err(DecodeError::LengthOverCap {
                    type_name,
                    len: u64::from(num_keys),
                    cap: MAX_KEYS,
                });
            }
            (0..num_keys)
                .map(|_| KeyHash::decode_from(reader))
                .collect::<Result<Vec<KeyHash>, DecodeError>>()
        };
        Ok(Self {
            owner: read_key_hashes("RecordSigners.owner")?,
            custodian: read_key_hashes("RecordSigners.custodian")?,
        })
    }
}

impl RecordSigners {
    /// The keys of the signatures a transaction carries, `key_hashes`
    /// ([`Transaction::signer_key_hashes`]): one key per role at most.
    pub fn of_signatures(key_hashes: SignerKeyHashes) -> Self {
        Self {
            owner: key_hashes.owner.into_iter().collect(),
            custodian: key_hashes.custodian.into_iter().collect(),
        }
    }

    /// The keys of the signatures `transaction` carries. They signed it once its
    /// authorization is verified, which is the caller's to have done.
    pub fn of_transaction(transaction: &Transaction) -> Self {
        Self::of_signatures(transaction.signer_key_hashes())
    }

    /// The keys as execution takes them, one per signer of a signer set; `None` where they
    /// are not at most one key of each role and at least one key, as no transaction's
    /// signatures are.
    pub fn as_signers(&self) -> Option<Signers> {
        Some(match (self.owner.as_slice(), self.custodian.as_slice()) {
            ([owner], []) => Signers::Owner(*owner),
            ([owner], [custodian]) => Signers::Both {
                owner: *owner,
                custodian: *custodian,
            },
            ([], [custodian]) => Signers::Guardian(*custodian),
            _ => return None,
        })
    }

    /// The entries the proof must cover for the transaction `tx_hash`: one per key, the
    /// account's first, each in its definition's order (design §8.3 step 4).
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
/// are `signer_keys`: the keys the block's transaction list names, as bits under the configs
/// in force at the transaction's point, as executing the block found them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotTheSigners {
    pub signer_keys: SignerKeys,
}

impl fmt::Display for NotTheSigners {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the record does not name the listed keys: the account's bits are {:#010b} and \
             the custodian's {:#010b}",
            self.signer_keys.owner_keys.to_byte(),
            self.signer_keys.custody_keys.to_byte()
        )
    }
}

impl std::error::Error for NotTheSigners {}

/// The record of `transaction`, whose signatures the node verified, in a block where the
/// keys that signed it are `signer_keys` under the configs in force at its point (design
/// §8.2): covered, with those bits, where `is_proven_scheme` says that a proof covers
/// signatures of the scheme of each signature it carries, the owner's and the custodian's;
/// not covered otherwise.
pub fn record_of(
    transaction: &Transaction,
    signer_keys: SignerKeys,
    is_proven_scheme: impl Fn(SignatureScheme) -> bool,
) -> AuthorizationRecord {
    let Transaction::Action { authorization, .. } = transaction;
    let is_covered = authorization
        .iter()
        .all(|signature| is_proven_scheme(signature.scheme()));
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
        } if owner_keys == signer_keys.owner_keys && custody_keys == signer_keys.custody_keys => {
            Ok(())
        }
        AuthorizationRecord::Covered { .. } => Err(NotTheSigners { signer_keys }),
    }
}

/// The entries a proof must cover for the transaction `tx_hash`, whose record is `record` and
/// which `signers` signed (design §8.3): none for a record that is not covered, and for a
/// covered one the transaction's hash with the hash of each of `signers`. The caller has
/// `signers` be the keys the block's transaction list names, whose bits under the configs in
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
