//! Reading and writing a merge-mining proof in the bytes pool software sends it: Namecoin's
//! `CAuxPow` (`src/auxpow.h` in namecoin-core), the argument of `submitauxblock`.
//!
//! The bytes are, in order: the parent block's coinbase transaction, the parent block's hash,
//! the coinbase's Merkle branch and its index in the parent block, the chain's Merkle branch
//! and its index in the aux tree, and the parent block's 80-byte header. Lists are a
//! `CompactSize` count and then the items; the indexes are 4 bytes, little-endian.
//!
//! A [`Seal`] holds the same proof without three of those fields. The parent block's hash is
//! the hash of the header that follows, and Namecoin itself writes zeros there: it is not
//! read. The chain's index is computed from the coinbase by [`crate::seal::expected_slot`];
//! the one a proof names is handed back beside the seal ([`read_aux_pow`]) for
//! [`Seal::check_chain_index`], since Namecoin and Dogecoin refuse a proof that names
//! another. The coinbase's index is always 0, and a proof that says otherwise is refused
//! here. The coinbase may come serialized with its witness (BIP 144);
//! the seal keeps it without, which is what its transaction ID hashes.
//! A witness in which no input has an item is refused, as Bitcoin's reader refuses it.
//!
//! Writing a seal as a proof ([`aux_pow_from_seal`]) puts the three fields back: the hash of
//! the header, a coinbase index of 0, and the chain's index as the coinbase and the chain ID fix
//! it. The coinbase goes out as the seal holds it, without a witness.
//!
//! Nothing is verified here: [`Seal::check`] does that.

use core::fmt;

use ledger_core::{BoundedBytes, BoundedVec, DecodeError, Reader};

use crate::seal::{
    BITCOIN_HEADER_BYTES, ChainId, CompactSizeError, Seal, SealError, Sha256dHash, aux_commitment,
    coinbase_input_script, expected_slot, read_compact_size, write_compact_size,
};

/// Most bytes of a proof. One whose parts fit a seal is under 19 KiB without the coinbase's
/// witness; the rest is room for a witness, which is not kept.
pub const MAX_AUX_POW_BYTES: usize = 32_768;

/// Why the bytes of a proof were refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuxPowError {
    /// More than [`MAX_AUX_POW_BYTES`].
    TooLong,
    /// The bytes end before the proof does.
    Truncated,
    /// Bytes follow the proof.
    TrailingBytes,
    /// A length is not in its shortest encoding.
    NonCanonicalLength,
    /// The coinbase transaction has the marker of a witness serialization but not its flag.
    WitnessFlag,
    /// The coinbase transaction is serialized with a witness in which no input has an item.
    /// Bitcoin's and Namecoin's readers refuse that encoding, whose transaction is the one the
    /// serialization without a witness already holds.
    SuperfluousWitness,
    /// The coinbase transaction, without its witness, is longer than a seal holds.
    CoinbaseTooLong,
    /// The proof places the coinbase transaction elsewhere than first in the parent block.
    CoinbaseNotFirst,
    /// The coinbase's Merkle branch is longer than a seal holds.
    CoinbaseBranchTooLong,
    /// The chain's Merkle branch is longer than a seal holds.
    AuxBranchTooLong,
}

impl fmt::Display for AuxPowError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, formatter)
    }
}

impl std::error::Error for AuxPowError {}

impl From<DecodeError> for AuxPowError {
    /// The reads here take fixed numbers of bytes, so the only way one fails is by running out.
    fn from(_: DecodeError) -> Self {
        Self::Truncated
    }
}

impl From<CompactSizeError> for AuxPowError {
    fn from(error: CompactSizeError) -> Self {
        match error {
            CompactSizeError::Truncated => Self::Truncated,
            CompactSizeError::NonCanonical => Self::NonCanonicalLength,
        }
    }
}

/// A proof as [`read_aux_pow`] reads it: the seal, and the field of the proof that a seal
/// does not hold and a node checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadAuxPow {
    pub seal: Seal,
    /// The slot the proof names for the chain in the aux tree, as written:
    /// [`Seal::check_chain_index`] says whether it is the chain's.
    pub chain_index: u32,
}

/// The seal that `aux_pow_bytes` hold, when they are exactly one proof in Namecoin's
/// serialization (see the module documentation): [`read_aux_pow`] without the chain's index.
///
/// # Errors
///
/// As [`read_aux_pow`].
pub fn seal_from_aux_pow(aux_pow_bytes: &[u8]) -> Result<Seal, AuxPowError> {
    read_aux_pow(aux_pow_bytes).map(|read| read.seal)
}

/// The seal and the chain's index that `aux_pow_bytes` hold, when they are exactly one proof
/// in Namecoin's serialization (see the module documentation). The parent block's hash is
/// read and dropped, whatever it is.
///
/// # Errors
///
/// An [`AuxPowError`] when the bytes are not one proof, or when a part is larger than a seal
/// holds.
pub fn read_aux_pow(aux_pow_bytes: &[u8]) -> Result<ReadAuxPow, AuxPowError> {
    if aux_pow_bytes.len() > MAX_AUX_POW_BYTES {
        return Err(AuxPowError::TooLong);
    }
    let mut reader = Reader::new(aux_pow_bytes);

    let coinbase_tx = take_tx_without_witness(aux_pow_bytes, &mut reader)?;
    let coinbase_tx = BoundedBytes::new(coinbase_tx).map_err(|_| AuxPowError::CoinbaseTooLong)?;
    let _parent_block_hash: [u8; 32] = reader.take_array()?;
    let coinbase_branch = read_branch(&mut reader, AuxPowError::CoinbaseBranchTooLong)?;
    if reader.read_u32()? != 0 {
        return Err(AuxPowError::CoinbaseNotFirst);
    }
    let aux_branch = read_branch(&mut reader, AuxPowError::AuxBranchTooLong)?;
    let chain_index = reader.read_u32()?;
    let bitcoin_header: [u8; BITCOIN_HEADER_BYTES] = reader.take_array()?;
    if reader.remaining_len() != 0 {
        return Err(AuxPowError::TrailingBytes);
    }
    Ok(ReadAuxPow {
        seal: Seal {
            bitcoin_header,
            coinbase_tx,
            coinbase_branch,
            aux_branch,
        },
        chain_index,
    })
}

/// `seal` as a proof in Namecoin's serialization (see the module documentation), for the chain
/// `chain_id`: the bytes [`seal_from_aux_pow`] reads back as `seal`. The parent block's hash is
/// the SHA-256d hash of the seal's Bitcoin header, and the chain's index is the slot of
/// `chain_id` in the aux tree, from the slot nonce in the coinbase and the length of the aux
/// branch. A proof is at most [`MAX_AUX_POW_BYTES`], whatever the seal.
///
/// Nothing is verified: a seal that fails [`Seal::check`] is written all the same, if its
/// coinbase can be read.
///
/// # Errors
///
/// A [`SealError`] when the chain's index cannot be read from the coinbase: it is not a
/// well-formed coinbase ([`SealError::Coinbase`]), or its input script has no commitment
/// ([`SealError::NoMagic`], [`SealError::RepeatedMagic`], [`SealError::CommitmentTruncated`]).
pub fn aux_pow_from_seal(seal: &Seal, chain_id: ChainId) -> Result<Vec<u8>, SealError> {
    let input_script = coinbase_input_script(seal.coinbase_tx.as_slice())?;
    let slot_nonce = aux_commitment(input_script)?.slot_nonce;
    let chain_index = expected_slot(slot_nonce, chain_id, seal.aux_branch.len());

    let mut aux_pow_bytes = Vec::new();
    aux_pow_bytes.extend_from_slice(seal.coinbase_tx.as_slice());
    aux_pow_bytes.extend_from_slice(&Sha256dHash::of(&seal.bitcoin_header).0);
    write_branch(&mut aux_pow_bytes, seal.coinbase_branch.as_slice());
    // The coinbase is the first transaction of the parent block.
    aux_pow_bytes.extend_from_slice(&0u32.to_le_bytes());
    write_branch(&mut aux_pow_bytes, seal.aux_branch.as_slice());
    aux_pow_bytes.extend_from_slice(&chain_index.to_le_bytes());
    aux_pow_bytes.extend_from_slice(&seal.bitcoin_header);
    Ok(aux_pow_bytes)
}

/// Writes a Merkle branch: a `CompactSize` count, then the hashes.
fn write_branch(out: &mut Vec<u8>, branch: &[Sha256dHash]) {
    write_compact_size(
        out,
        u64::try_from(branch.len()).expect("a length fits 64 bits"),
    );
    for hash in branch {
        out.extend_from_slice(&hash.0);
    }
}

/// Reads the Bitcoin transaction that `bytes` start with, with or without its witness, and
/// returns it serialized without: the version, the inputs and outputs, and the lock time.
/// `reader` is a reader over `bytes` that has read nothing yet.
///
/// Only the lengths are followed. Whether it is a coinbase is [`Seal::check`]'s question.
fn take_tx_without_witness(bytes: &[u8], reader: &mut Reader<'_>) -> Result<Vec<u8>, AuxPowError> {
    const VERSION_BYTES: usize = 4;
    const OUTPOINT_BYTES: usize = 32 + 4;
    // The reader started at the first of `bytes`, so what it has read is what is not left.
    let offset = |reader: &Reader<'_>| bytes.len() - reader.remaining_len();
    let version = reader.take(VERSION_BYTES)?;

    // BIP 144: a zero where the number of inputs would be, then a flag of 1. A transaction
    // has at least one input, so a zero there is never a count.
    let has_witness = bytes.get(VERSION_BYTES) == Some(&0);
    if has_witness {
        reader.take(1)?;
        if reader.read_u8()? != 1 {
            return Err(AuxPowError::WitnessFlag);
        }
    }

    let inputs_start = offset(reader);
    let num_inputs = read_compact_size(reader)?;
    // Each pass takes bytes or fails, so the bytes left bound the passes whatever the count.
    for _ in 0..num_inputs {
        reader.take(OUTPOINT_BYTES)?;
        skip_bytes_with_length(reader)?;
        let _sequence = reader.take(4)?;
    }
    let num_outputs = read_compact_size(reader)?;
    for _ in 0..num_outputs {
        let _value = reader.take(8)?;
        skip_bytes_with_length(reader)?;
    }
    let inputs_and_outputs = &bytes[inputs_start..offset(reader)];

    if has_witness {
        let mut some_input_has_an_item = false;
        for _ in 0..num_inputs {
            let num_items = read_compact_size(reader)?;
            some_input_has_an_item |= num_items != 0;
            for _ in 0..num_items {
                skip_bytes_with_length(reader)?;
            }
        }
        if !some_input_has_an_item {
            return Err(AuxPowError::SuperfluousWitness);
        }
    }
    let lock_time = reader.take(4)?;

    let mut tx = Vec::with_capacity(version.len() + inputs_and_outputs.len() + lock_time.len());
    tx.extend_from_slice(version);
    tx.extend_from_slice(inputs_and_outputs);
    tx.extend_from_slice(lock_time);
    Ok(tx)
}

/// Skips a `CompactSize` length and that many bytes: a script, or an item of a witness.
fn skip_bytes_with_length(reader: &mut Reader<'_>) -> Result<(), AuxPowError> {
    let len = read_compact_size(reader)?;
    // A length that does not fit a `usize` is longer than any input.
    let len = usize::try_from(len).map_err(|_| AuxPowError::Truncated)?;
    reader.take(len)?;
    Ok(())
}

/// Reads a Merkle branch: a `CompactSize` count, then that many hashes. A count over `MAX` is
/// refused with `too_long` before anything is allocated.
fn read_branch<const MAX: usize>(
    reader: &mut Reader<'_>,
    too_long: AuxPowError,
) -> Result<BoundedVec<Sha256dHash, MAX>, AuxPowError> {
    let num_hashes = read_compact_size(reader)?;
    let num_hashes = usize::try_from(num_hashes)
        .ok()
        .filter(|num_hashes| *num_hashes <= MAX)
        .ok_or(too_long)?;
    let mut hashes = Vec::with_capacity(num_hashes);
    for _ in 0..num_hashes {
        hashes.push(Sha256dHash(reader.take_array()?));
    }
    Ok(BoundedVec::new(hashes)
        .expect("the count was checked against MAX before the hashes were read"))
}

#[cfg(test)]
#[path = "aux_pow_test.rs"]
mod aux_pow_test;
