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

use crate::authorization_proof::AuthorizationEntry;
use crate::transaction::{SignatureScheme, SignerKeyHashes, Transaction};
use crate::tx_execution::{SignerRole, Signers};

// One byte holds a bit per key of any definition.
const _: () = assert!(MAX_KEYS <= u8::BITS as usize);

/// Which keys of an account's definition signed a transaction: bit `i` is set if the key at
/// index `i` of the definition's key hashes signed. The definition is not part of it: the same
/// bits name other keys under another definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct KeyBits(u8);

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
        let mut named = Vec::with_capacity(self.num_keys() as usize);
        for index in 0..u8::BITS as usize {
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

/// The keys that signed one transaction of a block, as bits under the configs in force at
/// the transaction's point in that block: what execution found there. The same transaction
/// in another block may have other bits, since the configs in force may differ.
///
/// Encoded as two bytes: the owner's bits, then the guardian's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct SignerKeys {
    /// The keys of the account's config in force that signed.
    pub owner_keys: KeyBits,
    /// The keys of the config in force of the account's guardian that signed; empty unless
    /// the transaction's signer set is `both`.
    pub custody_keys: KeyBits,
}

impl SignerKeys {
    /// Checks that the bits name at most one key of each role, as the keys of a copy's
    /// signatures do: an authorization is one key and one signature (`AccountAuthorization`).
    /// Bits of more keys name no copy of the transaction, and would meet a threshold that no
    /// copy meets on a node that verifies the signatures.
    ///
    /// # Errors
    ///
    /// [`RecordError::MoreThanOneKey`] for the first role, the owner's then the custodian's,
    /// whose bits name more.
    pub fn check_one_key_per_role(self) -> Result<(), RecordError> {
        let roles = [
            (SignerRole::Owner, self.owner_keys),
            (SignerRole::Custodian, self.custody_keys),
        ];
        for (role, key_bits) in roles {
            // At most 8: a bit of a byte per key.
            let num_keys = key_bits.num_keys() as usize;
            if num_keys > 1 {
                return Err(RecordError::MoreThanOneKey { role, num_keys });
            }
        }
        Ok(())
    }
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
/// | 2 | the owner's bits, then the custodian's, one byte each | covered, co-signed |
///
/// A co-signed record whose custodian bits are empty is refused: that is the record of one not
/// co-signed, which has its own encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthorizationRecord {
    /// The proof does not cover the transaction: one of its signatures is of a scheme the
    /// circuit does not verify. The node fetches it whole and verifies its signatures.
    NotCovered,
    /// The proof covers every signature of the transaction.
    Covered {
        /// The keys of the account's config in force that signed.
        owner_keys: KeyBits,
        /// The keys of the config in force of the account's guardian that signed; empty
        /// unless the transaction is signed with the custodian.
        custody_keys: KeyBits,
    },
}

const NOT_COVERED_TAG: u8 = 0;
const OWNER_ONLY_TAG: u8 = 1;
const CO_SIGNED_TAG: u8 = 2;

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

/// Why the bits of a covered record name keys that cannot have authorized its transaction
/// under the configs in force at its point in its block (design §8.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    /// A bit names a key the account's config in force does not have.
    Owner(KeyBitOutOfRange),
    /// A bit names a key the config in force of the account's guardian does not have.
    Custodian(KeyBitOutOfRange),
    /// The record has custodian bits and the transaction is not signed with a custodian, so
    /// no key of one can have signed it.
    UnexpectedCustodianKeys,
    /// The bits of `role` name `num_keys` keys, fewer than the `threshold` of its config.
    BelowThreshold {
        role: SignerRole,
        threshold: u8,
        num_keys: usize,
    },
    /// The bits of `role` name `num_keys` keys, more than one: an authorization is one key and
    /// one signature, so no copy of the transaction was signed by them.
    MoreThanOneKey { role: SignerRole, num_keys: usize },
}

impl fmt::Display for RecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Owner(error) => write!(formatter, "the account's keys: {error}"),
            Self::Custodian(error) => write!(formatter, "the custodian's keys: {error}"),
            Self::UnexpectedCustodianKeys => write!(
                formatter,
                "custodian keys on a transaction that is not signed with a custodian"
            ),
            Self::BelowThreshold {
                role,
                threshold,
                num_keys,
            } => write!(
                formatter,
                "{} keys: the record names {num_keys}, and the threshold is {threshold}",
                whose(*role)
            ),
            Self::MoreThanOneKey { role, num_keys } => write!(
                formatter,
                "{} keys: the record names {num_keys}, and an authorization is one key",
                whose(*role)
            ),
        }
    }
}

impl std::error::Error for RecordError {}

/// Whose keys a role's bits name, for an error's text.
fn whose(role: SignerRole) -> &'static str {
    match role {
        SignerRole::Owner => "the account's",
        SignerRole::Custodian => "the custodian's",
    }
}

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

    /// The keys as execution takes them.
    pub fn as_signers(&self) -> Signers<'_> {
        Signers::Keys {
            owner: &self.owner,
            custodian: &self.custodian,
        }
    }

    /// The entries the proof must cover for the transaction `tx_id`: one per key, the
    /// account's first, each in its definition's order (design §8.3 step 4).
    pub fn entries(&self, tx_id: TxHash) -> impl Iterator<Item = AuthorizationEntry> + '_ {
        self.owner
            .iter()
            .chain(&self.custodian)
            .map(move |key_hash| AuthorizationEntry {
                tx_id,
                key_hash: *key_hash,
            })
    }
}

/// A covered record whose bits are not those of the keys that signed its transaction, which
/// are `signer_keys`: what the node found when it executed the block with the keys whose
/// signatures it verified, or that a proof it verified covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotTheSigners {
    pub signer_keys: SignerKeys,
}

impl fmt::Display for NotTheSigners {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the record does not name the keys that signed: the account's bits are {:#010b} \
             and the custodian's {:#010b}",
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
    let is_covered = is_proven_scheme(authorization.owner.scheme())
        && authorization
            .custody
            .as_ref()
            .is_none_or(|custody| is_proven_scheme(custody.scheme()));
    if !is_covered {
        return AuthorizationRecord::NotCovered;
    }
    AuthorizationRecord::Covered {
        owner_keys: signer_keys.owner_keys,
        custody_keys: signer_keys.custody_keys,
    }
}

/// Checks `record`, a record the node is given for a transaction of one of its own blocks,
/// against `signer_keys`, the keys that signed the transaction as executing that block found
/// them: a covered record names exactly those keys. A record that is not covered names none
/// and passes.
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

/// The entries a proof must cover for the transaction `tx_id`, whose record is `record` and
/// which `signers` signed (design §8.3): none for a record that is not covered, and for a
/// covered one the transaction's ID with the hash of each of `signers`. The caller has
/// `signers` be the keys the record names: from executing the block with the record's bits,
/// or checked against the bits ([`check_record`]).
pub fn covered_entries(
    tx_id: TxHash,
    record: AuthorizationRecord,
    signers: &RecordSigners,
) -> Vec<AuthorizationEntry> {
    match record {
        AuthorizationRecord::NotCovered => Vec::new(),
        AuthorizationRecord::Covered { .. } => signers.entries(tx_id).collect(),
    }
}

#[cfg(test)]
#[path = "authorization_record_test.rs"]
mod authorization_record_test;
