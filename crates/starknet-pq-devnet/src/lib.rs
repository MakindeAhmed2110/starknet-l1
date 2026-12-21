//! The processes of a Starknet L1 development network: `spq-devnet`, a node that may produce
//! blocks, `spq-tx-simulator`, the transaction simulator, and `spq-miner`, a miner.
//!
//! The real block producer is the `starknet-pq-producer` library. This crate is everything a development
//! network adds around it, none of which belongs in a real block producer:
//!
//! - [`chain_params`]: the genesis, `NodeConfig` and consensus rules every producer of a
//!   devnet derives from its network id, block interval, starting difficulty, minimum price
//!   and signature schemes. The base price stays at the minimum.
//!   Anyone can derive the keys of the accounts funded at genesis.
//! - [`difficulty_adjustment`]: the target set again once per period of blocks from the time
//!   the period took, as in Bitcoin, so that the network holds its block interval.
//! - [`devnet_rules`]: the consensus rules made of the above.
//! - [`devnet_producer`]: the block producer library composed with the above, and the run loop
//!   of a node, which processes built on the devnet extend.
//! - [`fake_payments`]: fabricated payments between simulator workers, which the devnet's
//!   transaction simulator signs and sends in place of real users.
//! - [`simulator`]: the transaction simulator's workload: its workers, their funding and the
//!   pace of its payments.
//! - [`tx_simulator`]: the transaction simulator as a process, a node that produces no blocks
//!   with the workload sending payments on it, and [`tx_simulator_cli`], its command line.
//! - [`wallet`]: the simulator's wallet, on a node that produces no blocks: the account keys
//!   and the pending transactions, one per account until its nonce is used (design §4.4).
//! - [`wallet_loop`]: reads the accounts' state from the node, sends orders, and announces
//!   pending transactions to peers again until they are included.
//! - [`metrics_endpoint`]: the process's figures in the Prometheus text format, served over
//!   HTTP for a monitoring system.
//! - [`mining_rpc_config`]: the mining calls' port as the command line asks for it, and the
//!   credentials it makes of that.
//! - [`cli`]: the command line of `spq-devnet`.
//! - [`rpc_miner_config`]: the command line of `spq-miner`, a miner that is given its work over
//!   a producer's mining RPC and runs no node, and where its credentials come from.
//! - [`rpc_miner`]: that miner as a process: the hashing threads and the task that fetches their
//!   work (the `starknet-pq-miner` library), with status lines.
//! - [`process_runtime`]: the logs and the runtime every binary starts with.
//! - [`local_miner`]: that miner beside a launched process, on its mining calls served on a
//!   loopback port, for flows and demos that need blocks.
//!
//! Peers come from the command line and the storage is in memory; both are the block producer library's
//! current limits, not devnet choices.

pub mod chain_params;
pub mod cli;
pub mod devnet_producer;
pub mod devnet_rules;
pub mod difficulty_adjustment;
pub mod fake_payments;
pub mod local_miner;
pub mod metrics_endpoint;
pub mod mining_rpc_config;
pub mod process_runtime;
pub mod rpc_miner;
pub mod rpc_miner_config;
pub mod simulator;
mod simulator_funding;
pub mod tx_simulator;
pub mod tx_simulator_cli;
pub mod wallet;
pub mod wallet_loop;
