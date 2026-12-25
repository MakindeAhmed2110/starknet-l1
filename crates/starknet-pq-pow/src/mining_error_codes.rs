//! The error codes of the mining calls (design §6.8), the numbers Bitcoin Core's RPC gives them
//! (`rpc/protocol.h`; each doc names Bitcoin Core's constant). A producer answers with them and
//! a miner tells its errors apart by them, so both take them from here.

/// The call has another number of parameters than its method takes (`RPC_MISC_ERROR`, which
/// Bitcoin Core answers with the method's usage).
pub const WRONG_PARAMS: i32 = -1;
/// A parameter is not a string (`RPC_TYPE_ERROR`).
pub const TYPE_ERROR: i32 = -3;
/// The address is not one (`RPC_INVALID_ADDRESS_OR_KEY`).
pub const INVALID_ADDRESS: i32 = -5;
/// The hash is malformed, or of no candidate the producer holds (`RPC_INVALID_PARAMETER`).
pub const UNKNOWN_BLOCK: i32 = -8;
/// `createauxblock`: the node has no candidate, since it is syncing, produces no blocks, or
/// its block production is stopped. `submitauxblock`: the node is syncing
/// (`RPC_CLIENT_IN_INITIAL_DOWNLOAD`).
pub const NO_WORK: i32 = -10;
/// The proof is not hex, or not one proof as pool software serializes it
/// (`RPC_DESERIALIZATION_ERROR`).
pub const UNDECODABLE_PROOF: i32 = -22;

#[cfg(test)]
#[path = "mining_error_codes_test.rs"]
mod mining_error_codes_test;
