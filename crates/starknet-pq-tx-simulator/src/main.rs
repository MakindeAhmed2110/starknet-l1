//! `spq-tx-simulator`: the transaction simulator of a Starknet L1 development network, a node
//! that sends fabricated payments. See `spq-tx-simulator --help`.

use std::ffi::OsString;
use std::process::ExitCode;

use starknet_pq_devnet::cli::Command;
use starknet_pq_devnet::process_runtime::start_logs_and_runtime;
use starknet_pq_tx_simulator::tx_simulator::run;
use starknet_pq_tx_simulator::tx_simulator_cli::{TX_SIMULATOR_USAGE, parse_tx_simulator_args};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match parse_tx_simulator_args(args) {
        Ok(Command::Help) => {
            println!("{TX_SIMULATOR_USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Command::Run(config)) => {
            let Some(runtime) = start_logs_and_runtime(config.node.verbose) else {
                return ExitCode::FAILURE;
            };
            match runtime.block_on(run(&config, &mut std::io::stdout())) {
                Ok(_status) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("tx-simulator failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(error) => {
            eprintln!("{error}\n\n{TX_SIMULATOR_USAGE}");
            ExitCode::from(2)
        }
    }
}
