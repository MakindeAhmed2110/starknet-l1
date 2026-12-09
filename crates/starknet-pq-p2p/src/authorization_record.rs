//! The record of a transaction in fast sync (design §8.2): what a node needs, beyond the block
//! and its own state, to know which keys signed. Signatures are not kept; a record says which
//! keys of the account's definition signed, a bit per key, and the proof of the checkpoint
//! covers the entries those bits give (design §8.3).
//!
//! Nothing here verifies anything. Whether the keys a record names are enough is execution's
//! check; whether they did sign is the proof's, on the entries.

use core::fmt;

use ledger_core::{
    AccountDefinition, Decode, DecodeError, Encode, KeyHash, MAX_KEYS, Reader, TxHash,
};

use crate::authorization_proof::AuthorizationEntry;
use crate::transaction::{SignatureScheme, SignerKeyHashes, Transaction, TransactionBody};
use crate::tx_execution::Signers;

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
        /// The keys of the account's definition that signed.
        owner_keys: KeyBits,
        /// The keys of the guardian's definition that signed; empty unless the
        /// transaction is signed with the custodian.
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

/// Whose bits of a record name a key its definition does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    Owner(KeyBitOutOfRange),
    Custodian(KeyBitOutOfRange),
    /// The record has custodian bits and the caller gave no custodian definition: the
    /// transaction is not signed with a custodian, so no key of one can have signed it.
    UnexpectedCustodianKeys,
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
        }
    }
}

impl std::error::Error for RecordError {}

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
    /// The keys that `owner_keys` and `custody_keys` name under the account's `definition`
    /// and, for a transaction signed with the custodian, the `custodian_definition` of the
    /// account's guardian. Both definitions are the caller's, read from the state at
    /// the transaction's point (design §8.3 steps 1 to 3); whether the keys meet the
    /// thresholds is execution's check.
    ///
    /// # Errors
    ///
    /// [`RecordError`] if a bit names a key its definition does not have, or custodian bits
    /// are set with no `custodian_definition`.
    pub fn of_covered(
        owner_keys: KeyBits,
        custody_keys: KeyBits,
        definition: &AccountDefinition,
        custodian_definition: Option<&AccountDefinition>,
    ) -> Result<Self, RecordError> {
        let owner = owner_keys
            .key_hashes(definition)
            .map_err(RecordError::Owner)?;
        let custodian = match custodian_definition {
            Some(custodian_definition) => custody_keys
                .key_hashes(custodian_definition)
                .map_err(RecordError::Custodian)?,
            None if custody_keys.is_empty() => Vec::new(),
            None => return Err(RecordError::UnexpectedCustodianKeys),
        };
        Ok(Self { owner, custodian })
    }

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
        Signers {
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

/// Why a covered record is not one a proof can cover for its transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoveredRecordError {
    /// The record's bits name a key the declared definition does not have, or a guardian's.
    Record(RecordError),
    /// The record names `num_keys` keys of the account, not one: a transaction carries one
    /// signature of its owner, so no copy of it was signed by any other number of them.
    NotOneKey { num_keys: usize },
    /// The transaction carries no declaration: the keys its record names are those of the
    /// config in force at its point in its block, which only the state there gives.
    NoDeclaration,
    /// The transaction is signed with the guardian, whose keys are those of the guardian's
    /// config in force, which only the state gives.
    SignedWithGuardian,
}

impl fmt::Display for CoveredRecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(error) => write!(formatter, "{error}"),
            Self::NotOneKey { num_keys } => write!(
                formatter,
                "a record that names {num_keys} keys of the account, not one"
            ),
            Self::NoDeclaration => write!(
                formatter,
                "a covered transaction that carries no declaration of its account"
            ),
            Self::SignedWithGuardian => {
                write!(formatter, "a covered transaction signed with the guardian")
            }
        }
    }
}

impl std::error::Error for CoveredRecordError {}

/// The record of `transaction`, whose signatures the node verified (design §8.2).
///
/// A proof covers a transaction only where the keys that signed it can be named from its
/// body alone: an account's first transaction, which carries the account's declaration,
/// signed by the owner alone with a key of that declaration, where `is_proven_scheme` says
/// that a proof covers signatures of its scheme. Every other transaction is not covered:
/// the keys of a later one are those of the config in force at its point in its block, and
/// naming them from the state there is not built yet (`docs/agents/WORKING_DESIGN.md`,
/// section 8).
pub fn record_of(
    transaction: &Transaction,
    is_proven_scheme: impl Fn(SignatureScheme) -> bool,
) -> AuthorizationRecord {
    let Transaction::Action {
        body,
        authorization,
    } = transaction;
    let Some(declaration) = &body.declaration else {
        return AuthorizationRecord::NotCovered;
    };
    if authorization.custody.is_some() || !is_proven_scheme(authorization.owner.scheme()) {
        return AuthorizationRecord::NotCovered;
    }
    let owner_key_hash = authorization.owner.public_key().key_hash();
    let Some(key_index) = declaration
        .definition
        .key_hashes()
        .iter()
        .position(|key_hash| *key_hash == owner_key_hash)
    else {
        return AuthorizationRecord::NotCovered;
    };
    AuthorizationRecord::Covered {
        owner_keys: KeyBits::from_byte(1 << key_index),
        custody_keys: KeyBits::NONE,
    }
}

/// The keys that `record` says signed the transaction with `body`: `None` for a record that
/// is not covered, and for a covered one the keys its bits name under the definition the
/// body declares. What execution checks against the config in force, and what the proof must
/// cover ([`RecordSigners::entries`]).
///
/// # Errors
///
/// [`CoveredRecordError`] for a covered record of a body that carries no declaration or is
/// signed with the guardian ([`record_of`] covers neither), and for one that names a key the
/// declared definition does not have, a guardian's key, or other than one key: the owner's
/// one signature.
pub fn covered_signers(
    body: &TransactionBody,
    record: AuthorizationRecord,
) -> Result<Option<RecordSigners>, CoveredRecordError> {
    let AuthorizationRecord::Covered {
        owner_keys,
        custody_keys,
    } = record
    else {
        return Ok(None);
    };
    let TransactionBody::Action(action) = body;
    let declaration = action
        .declaration
        .as_ref()
        .ok_or(CoveredRecordError::NoDeclaration)?;
    if action.signed_with_custodian() {
        return Err(CoveredRecordError::SignedWithGuardian);
    }
    let signers =
        RecordSigners::of_covered(owner_keys, custody_keys, &declaration.definition, None)
            .map_err(CoveredRecordError::Record)?;
    // The one owner signature a transaction carries (`AccountAuthorization`): a record of
    // more keys would meet a threshold that no copy of it can.
    if signers.owner.len() != 1 {
        return Err(CoveredRecordError::NotOneKey {
            num_keys: signers.owner.len(),
        });
    }
    Ok(Some(signers))
}

/// The entries a proof must cover for the transaction with `body`, whose record is `record`
/// (design §8.3): none for a record that is not covered, and for a covered one the
/// transaction's ID with the hash of each key the record names ([`covered_signers`]).
///
/// # Errors
///
/// What [`covered_signers`] returns.
pub fn covered_entries(
    body: &TransactionBody,
    record: AuthorizationRecord,
) -> Result<Vec<AuthorizationEntry>, CoveredRecordError> {
    Ok(covered_signers(body, record)?
        .map(|signers| signers.entries(body.tx_hash()).collect())
        .unwrap_or_default())
}

#[cfg(test)]
#[path = "authorization_record_test.rs"]
mod authorization_record_test;
