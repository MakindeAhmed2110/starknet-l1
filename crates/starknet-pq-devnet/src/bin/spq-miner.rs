//! `spq-miner`: a miner of a Starknet L1 development network, on one producer's mining RPC. See
//! `spq-miner --help`.

use std::ffi::OsString;
use std::process::ExitCode;

use starknet_pq_devnet::process_runtime::start_logs_and_runtime;
use starknet_pq_devnet::rpc_miner;
use starknet_pq_devnet::rpc_miner_config::{RpcMinerCommand, USAGE, parse_rpc_miner_args};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match parse_rpc_miner_args(&args) {
        Ok(RpcMinerCommand::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(RpcMinerCommand::Run(config)) => {
            let Some(runtime) = start_logs_and_runtime(config.verbose) else {
                return ExitCode::FAILURE;
            };
            match runtime.block_on(rpc_miner::run(*config, &mut std::io::stdout())) {
                Ok(_status) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("miner failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
