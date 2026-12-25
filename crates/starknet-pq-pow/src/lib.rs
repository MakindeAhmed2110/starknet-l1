//! Starknet L1 proof of work (design §6): Bitcoin merged mining in Namecoin's AuxPoW format.
//! [`aux_pow`] is the proof a block carries and its check against a block hash, a chain ID and
//! a target, in the one encoding a block stores and relays it in; [`submitted_aux_pow`] reads
//! the looser bytes pool software hands in; [`compact_target`] is the target in Bitcoin's
//! compact form and the full target it stands for, and [`work`] the work a target represents;
//! [`bitcoin_job`] is a simulated Bitcoin mining job, which makes an AuxPoW without a Bitcoin
//! node; [`mining_error_codes`] are the error codes of the mining calls, which a producer answers
//! with and a miner reads.
//!
//! It knows a block by its hash alone (the ledger crate's `BlockHash`): the block header and
//! the chain are the peer protocol's (`starknet-pq-p2p`), so a miner, which is no node, depends
//! on this crate and not on the protocol.

pub mod aux_pow;
pub mod bitcoin_job;
pub mod compact_target;
pub mod mining_error_codes;
pub mod submitted_aux_pow;
pub mod work;
