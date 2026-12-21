//! `spq-devnet`: one node of a Starknet L1 development network, which produces blocks for the
//! miners that call it. See `spq-devnet --help`.

use std::ffi::OsString;
use std::process::ExitCode;

use starknet_pq_devnet::cli::{Command, USAGE, parse_args};
use starknet_pq_devnet::devnet_producer::run;
use starknet_pq_devnet::process_runtime::start_logs_and_runtime;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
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
