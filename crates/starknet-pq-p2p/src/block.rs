//! Block headers and blocks as relayed (design §6.1, §2.0).

use crate::hash::{Address, BlockHash, Digest, DomainTag, ledger_hash};
use crate::tx_list_entry::TxListEntry;
use ledger_core::quantities::GAS_PRICE_BYTES;
use ledger_core::{
    Decode, DecodeError, Encode, GasAmount, GasPrice, Height, Reader, decode_list, encode_list,
};
use starknet_pq_pow::aux_pow::AuxPow;
use starknet_pq_pow::compact_target::CompactTarget;

/// Domain tag of the block hash.
pub const BLOCK_HASH_TAG: DomainTag = DomainTag::new("SNPQ/BLOCK/v0");

/// Largest transaction list on the wire. A network may set a lower block limit.
pub const MAX_TXS_PER_BLOCK_WIRE: usize = 8_192;

/// A block header (design §6.1). Its proof of work is an [`AuxPow`] that commits to its hash and
/// travels beside it. The header has no state root. Its `release_commitment` covers only
/// the final outcomes for delayed transfers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockHeader {
    pub parent_hash: BlockHash,
    /// The number of blocks between this one and genesis, which is at height 0: the parent's
    /// height plus one (design §6.1). The block hash covers it, so a header states its own
    /// place in the chain.
    pub height: Height,
    /// Merkle root of the block's ordered transaction list, each transaction's hash with the
    /// hashes of the keys that signed it ([`crate::merkle::tx_list_root`]).
    pub tx_list_commitment: Digest,
    /// Merkle root of final releases in order ([`crate::release_outcome::release_commitment`]).
    /// Each node derives them from state and rejects any mismatch with the header.
    pub release_commitment: Digest,
    /// Gas of the block's transactions. Every one of them executes, so it is also the paid gas.
    pub gas_used: GasAmount,
    /// The base price in force for this block, computed from the parent's base price and gas.
    pub base_price: GasPrice,
    /// The account the block reward is minted into (design §6.4).
    pub reward_address: Address,
    /// Seconds since the Unix epoch.
    pub timestamp: u64,
    pub difficulty_target: CompactTarget,
}

impl BlockHeader {
    /// Encoded size, in bytes.
    pub const ENCODED_BYTES: usize = 32 + 8 + 32 + 32 + 8 + GAS_PRICE_BYTES + 32 + 8 + 4;

    /// The block hash: `H(BLOCK_HASH_TAG, encoding)`. It does not cover the AuxPoW, so a block is
    /// the same block under any AuxPoW.
    pub fn hash(&self) -> BlockHash {
        BlockHash(ledger_hash(BLOCK_HASH_TAG, &[&self.encode()]))
    }
}

impl Encode for BlockHeader {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.parent_hash.encode_to(out);
        self.height.encode_to(out);
        self.tx_list_commitment.encode_to(out);
        self.release_commitment.encode_to(out);
        self.gas_used.encode_to(out);
        self.base_price.encode_to(out);
        self.reward_address.encode_to(out);
        self.timestamp.encode_to(out);
        self.difficulty_target.encode_to(out);
    }
}

impl Decode for BlockHeader {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            parent_hash: BlockHash::decode_from(reader)?,
            height: Height::decode_from(reader)?,
            tx_list_commitment: Digest::decode_from(reader)?,
            release_commitment: Digest::decode_from(reader)?,
            gas_used: GasAmount::decode_from(reader)?,
            base_price: GasPrice::decode_from(reader)?,
            reward_address: Address::decode_from(reader)?,
            timestamp: reader.read_u64()?,
            difficulty_target: CompactTarget::decode_from(reader)?,
        })
    }
}

/// A header with its proof of work, as header sync carries it (design §3.1).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HeaderWithAuxPow {
    pub header: BlockHeader,
    pub aux_pow: AuxPow,
}

impl HeaderWithAuxPow {
    /// Largest encoded size, in bytes.
    pub const MAX_ENCODED_BYTES: usize = BlockHeader::ENCODED_BYTES + AuxPow::MAX_ENCODED_BYTES;

    pub fn hash(&self) -> BlockHash {
        self.header.hash()
    }
}

impl Encode for HeaderWithAuxPow {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.header.encode_to(out);
        self.aux_pow.encode_to(out);
    }
}

impl Decode for HeaderWithAuxPow {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            header: BlockHeader::decode_from(reader)?,
            aux_pow: AuxPow::decode_from(reader)?,
        })
    }
}

/// A block as relayed: its header, its AuxPoW and its ordered transaction list, each
/// transaction's hash with the hashes of the keys of the copy the block holds, whose payloads
/// travel separately (design §2.0).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RelayedBlock {
    pub header: BlockHeader,
    /// Boxed: an AuxPoW is larger than the rest of the block's fixed part.
    pub aux_pow: Box<AuxPow>,
    pub tx_list: Vec<TxListEntry>,
}

impl RelayedBlock {
    pub fn hash(&self) -> BlockHash {
        self.header.hash()
    }
}

impl Encode for RelayedBlock {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.header.encode_to(out);
        self.aux_pow.encode_to(out);
        encode_list(&self.tx_list, out);
    }
}

impl Decode for RelayedBlock {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            header: BlockHeader::decode_from(reader)?,
            aux_pow: Box::new(AuxPow::decode_from(reader)?),
            tx_list: decode_list(reader, "RelayedBlock.tx_list", MAX_TXS_PER_BLOCK_WIRE)?,
        })
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::merkle::tx_list_root;
    use crate::release_outcome::release_commitment;
    use starknet_pq_pow::bitcoin_job::BitcoinJob;
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, MutexGuard};

    /// The height of each header a test mined ([`aux_pow_with_extra_nonce`]), by its hash, so
    /// that [`header`] can stamp a child from its parent's hash alone. Shared by the tests of
    /// a process: a hash has one height, so they cannot disagree.
    static MINED_HEIGHTS: LazyLock<Mutex<HashMap<BlockHash, Height>>> =
        LazyLock::new(Mutex::default);

    fn mined_heights() -> MutexGuard<'static, HashMap<BlockHash, Height>> {
        MINED_HEIGHTS
            .lock()
            .expect("no test panics while it holds the heights")
    }

    /// A header on `parent_hash` with an empty transaction list, no release, base price 1 and
    /// the easiest target; `salt` tells siblings apart, through the reward address. Its height
    /// is one above the parent's when a test mined the parent, and 1 otherwise, as on a genesis
    /// block: a caller whose parent was never mined and is no genesis block sets the height.
    pub(crate) fn header(parent_hash: BlockHash, salt: u64) -> BlockHeader {
        let mut reward_address = [0u8; 32];
        reward_address[..8].copy_from_slice(&salt.to_le_bytes());
        let parent_height = mined_heights()
            .get(&parent_hash)
            .copied()
            .unwrap_or(Height::GENESIS);
        BlockHeader {
            parent_hash,
            height: parent_height + 1,
            tx_list_commitment: tx_list_root(&[]),
            release_commitment: release_commitment(&[]),
            gas_used: GasAmount(0),
            base_price: GasPrice(1),
            reward_address: Address::from(reward_address),
            timestamp: 1_700_000_000,
            difficulty_target: CompactTarget::EASIEST,
        }
    }

    /// An AuxPoW of `header` that meets the easiest target; `extra_nonce` tells AuxPoWs of one
    /// header apart.
    pub(crate) fn aux_pow_with_extra_nonce(header: &BlockHeader, extra_nonce: u64) -> AuxPow {
        mined_heights().insert(header.hash(), header.height);
        BitcoinJob::new(&header.hash(), extra_nonce)
            .expect("a block hash without the magic")
            .grind(CompactTarget::EASIEST, 0, u32::MAX)
            .aux_pow
            .expect("about half of all nonces meet the easiest target")
    }

    /// An AuxPoW of `header` that meets the easiest target.
    pub(crate) fn aux_pow(header: &BlockHeader) -> AuxPow {
        aux_pow_with_extra_nonce(header, 0)
    }

    /// `header` with [`aux_pow`].
    pub(crate) fn with_aux_pow(header: BlockHeader) -> HeaderWithAuxPow {
        HeaderWithAuxPow {
            header,
            aux_pow: aux_pow(&header),
        }
    }

    /// The block of `header` and `tx_list` as relayed, with [`aux_pow`].
    pub(crate) fn relayed(header: BlockHeader, tx_list: Vec<TxListEntry>) -> RelayedBlock {
        RelayedBlock {
            header,
            aux_pow: Box::new(aux_pow(&header)),
            tx_list,
        }
    }
}

#[cfg(test)]
#[path = "block_test.rs"]
mod tests;
