//! `spq-devnet`: one block producer of a Starknet L1 development network. See `spq-devnet --help`.

use std::ffi::OsString;
use std::process::ExitCode;

use starknet_pq_devnet::cli::{Command, USAGE, parse_args};
use starknet_pq_devnet::devnet_producer::run;
use starknet_pq_devnet::rpc_miner;
use starknet_pq_devnet::rpc_miner_config::{
    RpcMinerCommand, is_rpc_miner_command, parse_rpc_miner_args,
};
use tokio::runtime::Runtime;
use tracing::Level;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if is_rpc_miner_command(&args) {
        return match parse_rpc_miner_args(&args) {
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
        };
    }
    match parse_args(args) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Command::Run(config)) => {
            let Some(runtime) = start_logs_and_runtime(config.verbose) else {
                return ExitCode::FAILURE;
            };
            match runtime.block_on(run(&config, &mut std::io::stdout())) {
                Ok(_status) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("producer failed: {error}");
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

/// Starts the logs, at debug level if `verbose`, and the runtime a process runs on; `None`
/// when the runtime did not start, which is reported.
fn start_logs_and_runtime(verbose: bool) -> Option<Runtime> {
    // Status lines take stdout; logs go to stderr so that neither waits on the other.
    tracing_subscriber::fmt()
        .with_max_level(if verbose { Level::DEBUG } else { Level::INFO })
        .with_writer(std::io::stderr)
        .init();
    match Runtime::new() {
        Ok(runtime) => Some(runtime),
        Err(error) => {
            eprintln!("runtime failed to start: {error}");
            None
        }
    }
}
