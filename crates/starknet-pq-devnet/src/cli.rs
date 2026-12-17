//! Command-line parsing.

use core::fmt;
use core::num::IntErrorKind;
use std::ffi::OsString;
use std::net::SocketAddr;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use ledger_core::{GasPrice, NonZeroGasPrice};
use starknet_pq_p2p::scheme_set::{SchemeSet, SchemeSetError};
use starknet_pq_p2p::transaction::SignatureScheme;
use starknet_pq_p2p::units::NetworkId;
use starknet_pq_proof_verifier::ProofFormat;

use crate::chain_params::{
    ChainParams, DEFAULT_BLOCK_INTERVAL_SECS, DEFAULT_NUM_FUNDED_ACCOUNTS,
    DIFFICULTY_PERIOD_BLOCKS, MAX_BLOCK_INTERVAL_SECS, MAX_FUNDED_ACCOUNTS, MIN_DIFFICULTY,
    MIN_FUNDED_ACCOUNTS,
};
use crate::devnet_producer::DevnetConfig;
use crate::fake_payments::MIN_PAYMENT_INTERVAL;
use crate::mining_rpc_config::{MiningFlags, MiningFlagsError, MiningPassword};

/// Expected hashes per block at the start when `--difficulty` is not given: about 10 seconds
/// for one miner of 9 million SHA-256d hashes per second (about what one optimized thread
/// does). Producers do not hash, so their number does not count.
pub const DEFAULT_DIFFICULTY: u64 = 90_000_000;
pub const DEFAULT_NETWORK: NetworkId = NetworkId(1);
/// Hash-based, like the rest of the design.
pub const DEFAULT_SCHEME: SignatureScheme = SignatureScheme::SlhBlake2s128s;
pub const DEFAULT_SEED: u64 = 2026;
pub const DEFAULT_STATUS_SECS: u64 = 5;
pub const MAX_STATUS_SECS: u64 = 3_600;

/// Payments the transaction simulator sends per block interval when `--txs-per-block` is not
/// given.
pub const DEFAULT_TX_SIMULATOR_TXS_PER_BLOCK: u64 = 5;

/// The usage text.
pub const USAGE: &str = "\
usage: spq-devnet run [--listen ADDR] [--peer ADDR]... [--producer N] [--data-dir DIR]
                      [--block-interval-secs N] [--difficulty N] [--fixed-difficulty] [--min-price N]
                      [--scheme NAME[,NAME]] [--network N] [--funded-accounts N]
                      [--metrics-listen ADDR] [--api-listen ADDR] [--status-secs N]
                      [--mining-listen ADDR] [--mining-user USER --mining-password PW]
                      [--mining-auth ENTRY]... [--mining-cookie-file PATH] [--mining-no-auth]
                      [--mining-target-name NAME]
                      [--run-secs N] [--verbose] [--insecure-test-proofs | --no-proofs]
                      [--replace-signatures]
       spq-devnet tx-simulator [--listen ADDR] [--peer ADDR]... [--txs-per-block N]
                      [--seed N] [--split-accounts] [--tx-simulator-first-account N]
                      [--tx-simulator-accounts N] [--data-dir DIR]
                      [--block-interval-secs N] [--difficulty N] [--fixed-difficulty] [--min-price N]
                      [--scheme NAME[,NAME]] [--network N] [--funded-accounts N]
                      [--metrics-listen ADDR] [--api-listen ADDR] [--status-secs N]
                      [--run-secs N] [--verbose] [--insecure-test-proofs | --no-proofs]
                      [--replace-signatures]

`run` runs one block producer of a Starknet L1 development network: the real producer (relay,
sync, templates, signature verification, execution) with the devnet's parameters. A producer
does no proof of work: with --mining-listen it hands block candidates to the miners that call
its mining RPC, and has a block once one of them hands in a proof of work for one. A network
without a miner makes no blocks.

The miner is its own binary, `spq-miner` (`spq-miner --help`).

`tx-simulator` runs the network's transaction simulator: a node that follows the chain without
producing blocks, holds the keys of the accounts the genesis state funds, sends signed payments
between them to the producers it is connected to, and tracks their balances and nonces. Several
may run on one network, each on accounts of its own (--tx-simulator-first-account).

Every process of a network must be started with the same --network, --block-interval-secs,
--difficulty, --fixed-difficulty, --min-price, --scheme and --funded-accounts.
Logs go to stderr, status lines to stdout. Ctrl-C or SIGTERM stops the process.

  --listen ADDR         address to accept peers on (default 127.0.0.1:0, a port the OS picks)
  --peer ADDR           a peer to dial, as ip:port or as host:port (a name is resolved again
                        every few seconds, so a peer whose address changes is found again);
                        repeatable. A peer that is not up yet is dialed again until it is
  --producer N          (run) produce blocks, with the reward address made from N (1 or more);
                        without it the process only relays
  --txs-per-block N     (tx-simulator) payments to send per block interval,
                        1 to 1024 (default 5), spread evenly over it and
                        at most 6000 a minute. A block holds at most one payment per funded
                        account, and about 565 by its gas
  --split-accounts      (tx-simulator) announce each account's payments to one producer only,
                        the accounts dealt out over the connected producers; the other
                        producers learn them from that one. Without it, to all connected
                        producers
  --tx-simulator-first-account N
                        (tx-simulator) pay only between the funded accounts from index N,
                        0 to 1022 (default 0). Simulators of one network given ranges that
                        do not overlap never send for the same account
  --tx-simulator-accounts N
                        (tx-simulator) pay only between N funded accounts from
                        --tx-simulator-first-account, 2 to --funded-accounts minus
                        --tx-simulator-first-account (default: all of them from there).
                        The others are left to people and to other simulators: this one
                        neither spends from them nor pays them
  --seed N              (tx-simulator) seed of the fabricated payments (default 2026)
  --data-dir DIR        keep the chain, the state and the pool in DIR and continue from them
                        on the next run; without it they are in memory and every run starts
                        from genesis. One directory per process
  --block-interval-secs N
                        the block interval, 1 to 86400 (default 10). Every 60 blocks the
                        difficulty is set again from the time they took, so as to hold it,
                        and the timeouts are multiples of it
  --min-price N         minimum base units per unit of gas, 1 or more (default 1)
  --difficulty N        expected hashes per block at the start, 2 or more (default 90000000).
                        The adjustment corrects it; a value near miners x hash rate x block
                        interval starts at the right pace
  --fixed-difficulty    keep the difficulty at --difficulty: no adjustment. The block interval
                        is then what the hash rate gives, and --block-interval-secs should
                        be set to it
  --scheme NAME[,NAME]  signature schemes the network accepts, of SLH-DSA-SHA2-128s,
                        SLH-BLAKE2s-128s, SLH-BLAKE2s-128f and SLH-DSA-SHA2-128f (default
                        SLH-BLAKE2s-128s), separated by commas with no space, as in
                        --scheme SLH-DSA-SHA2-128s,SLH-BLAKE2s-128s. The funded accounts
                        take them in turn
  --network N           network id (default 1)
  --funded-accounts N   accounts the genesis state funds and the transaction simulator pays
                        from, 2 to 1024 (default 256). Every process derives their keys when
                        it starts
  --metrics-listen ADDR answer GET /metrics on ADDR (ip:port) with the process's figures in
                        the Prometheus text format; without it there is no metrics endpoint.
                        Not authenticated: keep it inside the deployment
  --api-listen ADDR     serve the JSON-RPC API for wallets on ADDR (ip:port): POST /v0, and
                        GET /health for a load balancer; without it there is no API. Not
                        authenticated, and any web page may call it: give it a public
                        address only behind a load balancer that ends TLS and limits clients
  --mining-listen ADDR  (run) serve the mining calls for pool software on ADDR (ip:port):
                        POST /, behind HTTP basic authentication; without it there is no
                        such port. With none of the three credentials below, the cookie
                        file is written in the data directory
  --mining-user USER    (run) with --mining-password, a user the mining calls accept. The
  --mining-password PW  password is on the command line, where other users of the machine
                        can read it: prefer --mining-auth or the cookie file. PW is the
                        next argument and does not start with --
  --mining-auth ENTRY   (run) a user with a salted hash of its password, user:salt$hash as
                        Bitcoin Core's rpcauth and its rpcauth.py write it; may be repeated
  --mining-cookie-file PATH
                        (run) write the cookie file at PATH: one line __cookie__:PASSWORD
                        with a password new at every start, readable by its owner alone
                        and removed at exit (default: .cookie in the data directory, when
                        there is no other credential). The path is this process's own:
                        two processes on one path replace each other's cookie
  --mining-target-name NAME
                        (run) the name createauxblock answers the full target under: target
                        (default), or _target, the name Namecoin Core answers and some pool
                        software reads in its place
  --mining-no-auth      (run) serve the mining calls to every caller, with no credential
  --status-secs N       seconds between status lines, 1 to 3600 (default 5)
  --run-secs N          stop after N seconds; 0 runs until Ctrl-C (default 0)
  --verbose             log at debug level
  --insecure-test-proofs
                        (run, tx-simulator) take proofs of the insecure test format in place
                        of the standard one: no security at all, for tests and local runs
                        with a prover started the same way. Every node of a network must
                        agree
  --no-proofs           (run, tx-simulator) give the node no proof verifier: it accepts no
                        proof and asks its peers for none. By default a node verifies proofs
                        of the standard format and asks its peers for proven ranges (design
                        section 8)
  --replace-signatures  (run, tx-simulator) drop the signatures of the transactions a verified
                        chain proof covers, about 7.9 KB each, and keep their records (design
                        section 8.7). The node then cannot serve them to a node that syncs by
                        signatures. Not with --no-proofs";

/// A parsed command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Run a block producer or the transaction simulator.
    Run(Box<DevnetConfig>),
    /// Print the usage text.
    Help,
}

/// Why a command line was not understood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliError {
    /// No command was given.
    MissingCommand,
    /// The command is not one this binary has.
    UnknownCommand(String),
    /// The flag is not one the command takes.
    UnknownFlag(String),
    /// The flag is the last argument, with no value after it.
    MissingValue { flag: String },
    /// The flag's value is not a whole number.
    NotAWholeNumber { flag: String, value: String },
    /// The flag's value, `value` as given, is a whole number outside `min..=max`, possibly
    /// one too large for a `u64`.
    OutOfRange {
        flag: String,
        min: u64,
        max: u64,
        value: String,
    },
    /// The flag's value is not an `ip:port` socket address, nor, for `--peer`, a `host:port`
    /// name.
    NotAnAddress { flag: String, value: String },
    /// A name in the value of `--scheme` is not a signature scheme's.
    UnknownScheme(String),
    /// The value of `--scheme` names this scheme more than once.
    RepeatedScheme(SignatureScheme),
    /// The transaction simulator's accounts (`--tx-simulator-first-account` and
    /// `--tx-simulator-accounts`, end exclusive) reach past the accounts the network funds
    /// (`--funded-accounts`, or its default). Without `--tx-simulator-accounts` the range is
    /// the rest of the funded accounts, and two of them where fewer are left.
    TxSimulatorAccountsPastFunded {
        tx_simulator_accounts: Range<u64>,
        funded_accounts: u64,
    },
    /// `--replace-signatures` with `--no-proofs`: the node would verify no proof to replace a
    /// signature by.
    ReplaceSignaturesWithoutProofs,
    /// An argument is not valid UTF-8; `lossy` shows it with replacement characters.
    NotUnicode { lossy: String },
    /// The value of `--mining-password` is not valid UTF-8. It is not shown.
    MiningPasswordNotUnicode,
    /// The password is written as `--mining-password=VALUE`, which no flag here is. It is
    /// not shown.
    MiningPasswordInline,
    /// The flags of the mining calls' port do not go together.
    Mining(MiningFlagsError),
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCommand => write!(formatter, "missing command"),
            Self::UnknownCommand(command) => write!(formatter, "unknown command `{command}`"),
            Self::UnknownFlag(flag) => write!(formatter, "unknown flag `{flag}`"),
            Self::MissingValue { flag } => write!(formatter, "`{flag}` needs a value"),
            Self::NotAWholeNumber { flag, value } => {
                write!(formatter, "`{flag}` needs a whole number, got `{value}`")
            }
            Self::OutOfRange {
                flag,
                min,
                max,
                value,
            } => write!(
                formatter,
                "`{flag}` must be between {min} and {max}, got {value}"
            ),
            Self::NotAnAddress { flag, value } => {
                let forms = if flag == "--peer" {
                    "ip:port or host:port"
                } else {
                    "ip:port"
                };
                write!(
                    formatter,
                    "`{flag}` needs an {forms} address, got `{value}`"
                )
            }
            Self::UnknownScheme(name) => {
                write!(formatter, "unknown signature scheme `{name}`; the schemes:")?;
                SignatureScheme::ALL
                    .iter()
                    .try_for_each(|scheme| write!(formatter, " {scheme}"))
            }
            Self::RepeatedScheme(scheme) => {
                write!(formatter, "`--scheme` names {scheme} more than once")
            }
            Self::TxSimulatorAccountsPastFunded {
                tx_simulator_accounts,
                funded_accounts,
            } => write!(
                formatter,
                "the transaction simulator's accounts {tx_simulator_accounts:?} \
                 (`--tx-simulator-first-account`, `--tx-simulator-accounts`) reach past the \
                 {funded_accounts} accounts the network funds"
            ),
            Self::ReplaceSignaturesWithoutProofs => write!(
                formatter,
                "`--replace-signatures` needs a proof verifier, and `--no-proofs` gives none"
            ),
            Self::NotUnicode { lossy } => write!(formatter, "argument `{lossy}` is not UTF-8"),
            Self::MiningPasswordNotUnicode => {
                write!(formatter, "the value of `--mining-password` is not UTF-8")
            }
            Self::MiningPasswordInline => write!(
                formatter,
                "`--mining-password` takes its value as the next argument, not after `=`"
            ),
            Self::Mining(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for CliError {}

/// The configuration `run` starts from before its flags apply.
pub fn default_config() -> DevnetConfig {
    DevnetConfig {
        listen: SocketAddr::from(([127, 0, 0, 1], 0)),
        peers: Vec::new(),
        peer_names: Vec::new(),
        params: ChainParams {
            network: DEFAULT_NETWORK,
            difficulty: DEFAULT_DIFFICULTY,
            min_price: NonZeroGasPrice::MIN,
            schemes: SchemeSet::single(DEFAULT_SCHEME),
            num_funded_accounts: DEFAULT_NUM_FUNDED_ACCOUNTS,
            block_interval_secs: DEFAULT_BLOCK_INTERVAL_SECS,
            difficulty_period_blocks: Some(DIFFICULTY_PERIOD_BLOCKS),
        },
        relay_txs: true,
        producer_id: None,
        payment_interval: None,
        split_accounts: false,
        seed: DEFAULT_SEED,
        data_dir: None,
        metrics_listen: None,
        api_listen: None,
        mining_rpc: None,
        tx_simulator_accounts: None,
        status_interval: Duration::from_secs(DEFAULT_STATUS_SECS),
        run_for: None,
        verbose: false,
        proof_format: Some(ProofFormat::Standard),
        replace_proven_signatures: false,
    }
}

/// Parses the arguments after the program name, as the operating system passed them. The miner
/// is another binary, whose command line [`crate::rpc_miner_config::parse_rpc_miner_args`] reads.
///
/// # Errors
///
/// The first argument that is not UTF-8, or the first that is missing, unknown, malformed or
/// out of range.
pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Command, CliError> {
    let args: Vec<OsString> = args.into_iter().collect();
    // Before any other error, which may show an argument.
    check_mining_password_placement(&args)?;
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| {
            arg.into_string().map_err(|arg| CliError::NotUnicode {
                lossy: arg.to_string_lossy().into_owned(),
            })
        })
        .collect::<Result<_, _>>()?;
    let Some((command, flags)) = args.split_first() else {
        return Err(CliError::MissingCommand);
    };
    let process = match command.as_str() {
        "run" => Process::Producer,
        "tx-simulator" => Process::TxSimulator,
        "help" | "--help" | "-h" => return Ok(Command::Help),
        other => return Err(CliError::UnknownCommand(other.to_string())),
    };
    let tx_simulator = process == Process::TxSimulator;
    let mut config = default_config();
    if tx_simulator {
        // The transaction simulator's node keeps no pool of other people's transactions.
        config.relay_txs = false;
    }
    let mut txs_per_block = DEFAULT_TX_SIMULATOR_TXS_PER_BLOCK;
    let mut first_tx_simulator_account = None;
    let mut num_tx_simulator_accounts = None;
    let mut mining_flags = MiningFlags::default();
    let producer = process == Process::Producer;
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        if flag == "--help" || flag == "-h" {
            return Ok(Command::Help);
        }
        if flag == "--verbose" {
            config.verbose = true;
            continue;
        }
        if flag == "--insecure-test-proofs" {
            config.proof_format = Some(ProofFormat::InsecureTest);
            continue;
        }
        if flag == "--no-proofs" {
            config.proof_format = None;
            continue;
        }
        if flag == "--replace-signatures" {
            config.replace_proven_signatures = true;
            continue;
        }
        if tx_simulator && flag == "--split-accounts" {
            config.split_accounts = true;
            continue;
        }
        if producer && flag == "--mining-no-auth" {
            mining_flags.no_auth = true;
            continue;
        }
        if flag == "--fixed-difficulty" {
            config.params.difficulty_period_blocks = None;
            continue;
        }
        // The flag is recognized before its value is read, so a stray word or an unknown
        // flag in the last position is reported as unknown, not as missing a value.
        let run_flag = match flag.as_str() {
            "--listen" => RunFlag::Listen,
            "--peer" => RunFlag::Peer,
            "--producer" if process == Process::Producer => RunFlag::Producer,
            "--data-dir" => RunFlag::DataDir,
            "--difficulty" => RunFlag::Difficulty,
            "--min-price" => RunFlag::MinPrice,
            "--scheme" => RunFlag::Scheme,
            "--txs-per-block" if tx_simulator => RunFlag::TxsPerBlock,
            "--tx-simulator-accounts" if tx_simulator => RunFlag::TxSimulatorAccounts,
            "--tx-simulator-first-account" if tx_simulator => RunFlag::TxSimulatorFirstAccount,
            "--api-listen" => RunFlag::ApiListen,
            "--network" => RunFlag::Network,
            "--funded-accounts" => RunFlag::FundedAccounts,
            "--block-interval-secs" => RunFlag::BlockIntervalSecs,
            "--seed" if tx_simulator => RunFlag::Seed,
            "--metrics-listen" => RunFlag::MetricsListen,
            "--mining-listen" if producer => RunFlag::MiningListen,
            "--mining-user" if producer => RunFlag::MiningUser,
            "--mining-password" if producer => RunFlag::MiningPassword,
            "--mining-auth" if producer => RunFlag::MiningAuth,
            "--mining-cookie-file" if producer => RunFlag::MiningCookieFile,
            "--mining-target-name" if producer => RunFlag::MiningTargetName,
            "--status-secs" => RunFlag::StatusSecs,
            "--run-secs" => RunFlag::RunSecs,
            other => return Err(CliError::UnknownFlag(other.to_string())),
        };
        // A flag that takes `--mining-password` for its value would leave the password to
        // be read as a flag, and shown as an unknown one.
        let value = flags
            .next()
            .filter(|value| *value != "--mining-password")
            .ok_or_else(|| CliError::MissingValue { flag: flag.clone() })?;
        match run_flag {
            RunFlag::Listen => config.listen = parse_addr(flag, value)?,
            RunFlag::Peer => match parse_addr(flag, value) {
                Ok(addr) => config.peers.push(addr),
                Err(_) if is_host_and_port(value) => config.peer_names.push(value.clone()),
                Err(error) => return Err(error),
            },
            RunFlag::Producer => {
                config.producer_id = Some(parse_in_range(flag, value, 1, u64::MAX)?)
            }
            RunFlag::DataDir => config.data_dir = Some(PathBuf::from(value)),
            RunFlag::MinPrice => {
                let price = parse_in_range(flag, value, 1, u64::MAX)?;
                config.params.min_price = NonZeroGasPrice::new(GasPrice(u128::from(price)))
                    .expect("the command line requires a positive price");
            }
            RunFlag::Difficulty => {
                config.params.difficulty = parse_in_range(flag, value, MIN_DIFFICULTY, u64::MAX)?;
            }
            RunFlag::Scheme => config.params.schemes = parse_schemes(value)?,
            RunFlag::TxsPerBlock => {
                txs_per_block = parse_in_range(flag, value, 1, MAX_FUNDED_ACCOUNTS)?;
            }
            RunFlag::TxSimulatorAccounts => {
                num_tx_simulator_accounts = Some(parse_in_range(
                    flag,
                    value,
                    MIN_FUNDED_ACCOUNTS,
                    MAX_FUNDED_ACCOUNTS,
                )?);
            }
            RunFlag::TxSimulatorFirstAccount => {
                first_tx_simulator_account = Some(parse_in_range(
                    flag,
                    value,
                    0,
                    MAX_FUNDED_ACCOUNTS - MIN_FUNDED_ACCOUNTS,
                )?);
            }
            RunFlag::ApiListen => config.api_listen = Some(parse_addr(flag, value)?),
            RunFlag::FundedAccounts => {
                config.params.num_funded_accounts =
                    parse_in_range(flag, value, MIN_FUNDED_ACCOUNTS, MAX_FUNDED_ACCOUNTS)?;
            }
            RunFlag::BlockIntervalSecs => {
                config.params.block_interval_secs =
                    parse_in_range(flag, value, 1, MAX_BLOCK_INTERVAL_SECS)?;
            }
            RunFlag::Network => {
                config.params.network = NetworkId(parse_in_range(flag, value, 0, u64::MAX)?);
            }
            RunFlag::Seed => config.seed = parse_in_range(flag, value, 0, u64::MAX)?,
            RunFlag::MetricsListen => config.metrics_listen = Some(parse_addr(flag, value)?),
            RunFlag::MiningListen => mining_flags.listen = Some(parse_addr(flag, value)?),
            RunFlag::MiningUser => mining_flags.user = Some(value.clone()),
            RunFlag::MiningPassword => mining_flags.password = Some(MiningPassword::new(value)),
            RunFlag::MiningAuth => mining_flags.salted_hashes.push(value.clone()),
            RunFlag::MiningCookieFile => mining_flags.cookie_file = Some(PathBuf::from(value)),
            RunFlag::MiningTargetName => mining_flags.target_name = Some(value.clone()),
            RunFlag::StatusSecs => {
                config.status_interval =
                    Duration::from_secs(parse_in_range(flag, value, 1, MAX_STATUS_SECS)?);
            }
            RunFlag::RunSecs => {
                let run_secs = parse_in_range(flag, value, 0, u64::MAX)?;
                config.run_for = (run_secs > 0).then(|| Duration::from_secs(run_secs));
            }
        }
    }
    // After every flag: the data directory may follow on the command line.
    config.mining_rpc = mining_flags
        .into_config(config.data_dir.as_deref())
        .map_err(CliError::Mining)?;
    // After every flag: `--no-proofs` may follow on the command line.
    if config.replace_proven_signatures && config.proof_format.is_none() {
        return Err(CliError::ReplaceSignaturesWithoutProofs);
    }
    // After every flag: the number of funded accounts may follow on the command line.
    if first_tx_simulator_account.is_some() || num_tx_simulator_accounts.is_some() {
        let funded_accounts = config.params.num_funded_accounts;
        let first = first_tx_simulator_account.unwrap_or(0);
        // Without a count, the rest of the funded accounts; where fewer than two are left, the
        // two a simulator needs, which the check below refuses.
        let count = num_tx_simulator_accounts.unwrap_or_else(|| {
            funded_accounts
                .checked_sub(first)
                .filter(|rest| *rest >= MIN_FUNDED_ACCOUNTS)
                .unwrap_or(MIN_FUNDED_ACCOUNTS)
        });
        let end = first
            .checked_add(count)
            .expect("both are at most MAX_FUNDED_ACCOUNTS");
        if end > funded_accounts {
            return Err(CliError::TxSimulatorAccountsPastFunded {
                tx_simulator_accounts: first..end,
                funded_accounts,
            });
        }
        config.tx_simulator_accounts = Some(first..end);
    }
    if tx_simulator {
        // After every flag: the block interval may follow the payments on the command line.
        config.payment_interval = Some(payment_interval(
            txs_per_block,
            config.params.block_interval_secs,
        ));
    }
    Ok(Command::Run(Box::new(config)))
}

/// The time between two payments that makes `txs_per_block` of them per block interval of
/// `block_interval_secs` seconds, to the millisecond below and [`MIN_PAYMENT_INTERVAL`] at
/// least.
///
/// # Panics
///
/// If `txs_per_block` is zero.
pub fn payment_interval(txs_per_block: u64, block_interval_secs: u64) -> Duration {
    Duration::from_millis(block_interval_secs.saturating_mul(1_000) / txs_per_block)
        .max(MIN_PAYMENT_INTERVAL)
}

/// What a command runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Process {
    Producer,
    TxSimulator,
}

/// The start of a password written in one argument with its flag.
const INLINE_MINING_PASSWORD: &str = "--mining-password=";

/// Refuses a command line on which an error could show a mining password, before anything
/// else reads `args`, the arguments of a process wherever they stand, the command included:
/// one that starts with `--mining-password=`, and one after `--mining-password` that is not
/// UTF-8 or starts with `--`, which is a flag in the place of the password and would leave
/// the password to be read as something else. So a password does not start with `--`.
///
/// # Errors
///
/// [`CliError::MiningPasswordInline`], [`CliError::MiningPasswordNotUnicode`], or
/// [`CliError::MissingValue`] of `--mining-password`. None shows any of the arguments.
pub fn check_mining_password_placement(args: &[OsString]) -> Result<(), CliError> {
    let mut after_mining_password = false;
    for arg in args {
        let lossy = arg.to_string_lossy();
        let is_unicode = arg.to_str().is_some();
        if lossy.starts_with(INLINE_MINING_PASSWORD) {
            return Err(if is_unicode {
                CliError::MiningPasswordInline
            } else {
                CliError::MiningPasswordNotUnicode
            });
        }
        if after_mining_password {
            if !is_unicode {
                return Err(CliError::MiningPasswordNotUnicode);
            }
            if lossy.starts_with("--") {
                return Err(CliError::MissingValue {
                    flag: "--mining-password".to_string(),
                });
            }
        }
        after_mining_password = lossy == "--mining-password";
    }
    Ok(())
}

/// The flags the commands take with a value.
enum RunFlag {
    Listen,
    Peer,
    Producer,
    DataDir,
    Difficulty,
    MinPrice,
    Scheme,
    TxsPerBlock,
    TxSimulatorAccounts,
    TxSimulatorFirstAccount,
    ApiListen,
    Network,
    FundedAccounts,
    BlockIntervalSecs,
    Seed,
    MetricsListen,
    MiningListen,
    MiningUser,
    MiningPassword,
    MiningAuth,
    MiningCookieFile,
    MiningTargetName,
    StatusSecs,
    RunSecs,
}

/// The schemes `value` names, separated by commas, each as its standard writes it in any case.
fn parse_schemes(value: &str) -> Result<SchemeSet, CliError> {
    let schemes = value
        .split(',')
        .map(|name| {
            SignatureScheme::ALL
                .into_iter()
                .find(|scheme| scheme.name().eq_ignore_ascii_case(name))
                .ok_or_else(|| CliError::UnknownScheme(name.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    SchemeSet::new(&schemes).map_err(|error| match error {
        SchemeSetError::Repeated(scheme) => CliError::RepeatedScheme(scheme),
        SchemeSetError::Empty => unreachable!("splitting a string gives at least one name"),
    })
}

/// The `ip:port` socket address `value` of `flag`.
pub(crate) fn parse_addr(flag: &str, value: &str) -> Result<SocketAddr, CliError> {
    value.parse().map_err(|_| CliError::NotAnAddress {
        flag: flag.to_string(),
        value: value.to_string(),
    })
}

/// Whether `value` is a `host:port` name: a host without spaces or colons, and a port.
fn is_host_and_port(value: &str) -> bool {
    value.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty()
            && !host.contains([':', ' ', '/'])
            && port.parse::<u16>().is_ok_and(|port| port > 0)
    })
}

/// Parses `value`, the value of `flag`, as a whole number in `min..=max`. A whole number too
/// large for a `u64` is out of range, not malformed. Public for the parsers of processes built
/// on the devnet, such as a prover's, so that their flags fail as the devnet's do.
///
/// # Errors
///
/// [`CliError::NotAWholeNumber`] for a value that is not a whole number;
/// [`CliError::OutOfRange`] for one outside `min..=max`.
pub fn parse_in_range(flag: &str, value: &str, min: u64, max: u64) -> Result<u64, CliError> {
    let out_of_range = || CliError::OutOfRange {
        flag: flag.to_string(),
        min,
        max,
        value: value.to_string(),
    };
    let number = value.parse::<u64>().map_err(|error| match error.kind() {
        IntErrorKind::PosOverflow => out_of_range(),
        _ => CliError::NotAWholeNumber {
            flag: flag.to_string(),
            value: value.to_string(),
        },
    })?;
    if !(min..=max).contains(&number) {
        return Err(out_of_range());
    }
    Ok(number)
}

#[cfg(test)]
#[path = "cli_test.rs"]
mod cli_test;
