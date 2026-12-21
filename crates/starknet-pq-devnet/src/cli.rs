//! Command-line parsing.

use core::fmt;
use core::num::IntErrorKind;
use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use starknet_pq_ledger_core::{GasPrice, NonZeroGasPrice};
use starknet_pq_p2p::checkpoint_cap::{CheckpointCap, MAX_CHECKPOINT_CAP, MIN_CHECKPOINT_CAP};
use starknet_pq_p2p::scheme_set::{SchemeSet, SchemeSetError};
use starknet_pq_p2p::transaction::SignatureScheme;
use starknet_pq_p2p::units::NetworkId;
use starknet_pq_proof_verifier::ProofFormat;

use crate::chain_params::{
    ChainParams, DEFAULT_BLOCK_INTERVAL_SECS, DIFFICULTY_PERIOD_BLOCKS, MAX_BLOCK_INTERVAL_SECS,
    MIN_DIFFICULTY,
};
use crate::devnet_producer::DevnetConfig;
use crate::fake_payments::MIN_PAYMENT_INTERVAL;
use crate::mining_rpc_config::{MiningFlags, MiningFlagsError, MiningPassword};
use crate::simulator::{MAX_SIMULATOR_ACCOUNTS, SimulatorConfig};

/// Expected hashes per block at the start when `--difficulty` is not given: about 10 seconds
/// for one miner of 9 million SHA-256d hashes per second (about what one optimized thread
/// does). Producers do not hash, so their number does not count.
const DEFAULT_DIFFICULTY: u64 = 90_000_000;
const DEFAULT_NETWORK: NetworkId = NetworkId(1);
/// Hash-based, like the rest of the design.
const DEFAULT_SCHEME: SignatureScheme = SignatureScheme::SlhBlake2s128s;
const DEFAULT_SEED: u64 = 2026;
pub const DEFAULT_STATUS_SECS: u64 = 5;
pub const MAX_STATUS_SECS: u64 = 3_600;

/// Payments the transaction simulator sends per block interval when `--txs-per-block` is not
/// given.
const DEFAULT_TX_SIMULATOR_TXS_PER_BLOCK: u64 = 5;
/// The most checkpoints a node with a proof verifier keeps unless `--keep-checkpoints` says
/// otherwise (design §8.7).
const DEFAULT_CHECKPOINT_CAP: CheckpointCap = match CheckpointCap::new(5) {
    Ok(cap) => cap,
    Err(_) => panic!("five checkpoints are within the bounds of a cap"),
};
/// The value of `--keep-checkpoints` for a node that keeps every checkpoint.
const KEEP_ALL_CHECKPOINTS: &str = "all";
const MAX_TXS_PER_INTERVAL: u64 = 1024;

/// The flags every node takes first: where it listens and whom it dials.
macro_rules! listen_and_peer_flags {
    () => {
        "  --listen ADDR         address to accept peers on (default 127.0.0.1:0, a port the OS picks)
  --peer ADDR           a peer to dial, as ip:port or as host:port (a name is resolved again
                        every few seconds, so a peer whose address changes is found again);
                        repeatable. A peer that is not up yet is dialed again until it is
"
    };
}

/// The flags of a node's chain, store and endpoints, which every process of a network but the
/// miner takes.
macro_rules! node_flags {
    () => {
        "  --data-dir DIR        keep the chain, the state and the pool in DIR and continue from them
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
                        --scheme SLH-DSA-SHA2-128s,SLH-BLAKE2s-128s. The simulator workers
                        take them in turn
  --network N           network id (default 1)
  --metrics-listen ADDR answer GET /metrics on ADDR (ip:port) with the process's figures in
                        the Prometheus text format; without it there is no metrics endpoint.
                        Not authenticated: keep it inside the deployment
  --api-listen ADDR     serve the JSON-RPC API for wallets on ADDR (ip:port): POST /v0, and
                        GET /health for a load balancer; without it there is no API. Not
                        authenticated, and any web page may call it: give it a public
                        address only behind a load balancer that ends TLS and limits clients
"
    };
}

/// The flags of a node's run, logs and proofs.
macro_rules! run_and_proof_flags {
    () => {
        "  --status-secs N       seconds between status lines, 1 to 3600 (default 5)
  --run-secs N          stop after N seconds; 0 runs until Ctrl-C (default 0)
  --verbose             log at debug level
  --insecure-test-proofs
                        take proofs of the insecure test format in place of the standard
                        one: no security at all, for tests and local runs with a prover
                        started the same way. Every node of a network must agree
  --no-proofs           give the node no proof verifier: it accepts no proof and asks its
                        peers for none. By default a node verifies proofs of the standard
                        format and asks its peers for proven ranges (design section 8)
  --replace-signatures  drop the signatures of the transactions a verified chain proof
                        covers, about 7.9 KB each, and keep their records (design section
                        8.7). The node then cannot serve them to a node that syncs by
                        signatures. Not with --no-proofs
  --keep-checkpoints N|all
                        keep the proofs of the last N checkpoints only, 2 to 1000000, about
                        1.2 MB each: each time the node makes one more, its oldest go (design
                        section 8.7). A new node still syncs its whole chain from proofs
                        through it (design section 8.5). With `all` the node keeps every
                        checkpoint. By default it keeps the last 5. Not with --no-proofs"
    };
}

/// What every process of a network must agree on, and where its output goes.
macro_rules! network_rule {
    () => {
        "\
Every process of a network must be started with the same --network, --block-interval-secs,
--difficulty, --fixed-difficulty, --min-price and --scheme.
Logs go to stderr, status lines to stdout. Ctrl-C or SIGTERM stops the process.
"
    };
}

/// The usage text of `spq-devnet`.
pub const USAGE: &str = concat!(
    "\
usage: spq-devnet run [--listen ADDR] [--peer ADDR]... [--producer N] [--data-dir DIR]
                      [--block-interval-secs N] [--difficulty N] [--fixed-difficulty] [--min-price N]
                      [--scheme NAME[,NAME]] [--network N]
                      [--metrics-listen ADDR] [--api-listen ADDR] [--status-secs N]
                      [--mining-listen ADDR] [--mining-user USER --mining-password PW]
                      [--mining-auth ENTRY]... [--mining-cookie-file PATH] [--mining-no-auth]
                      [--mining-target-name NAME]
                      [--run-secs N] [--verbose] [--insecure-test-proofs | --no-proofs]
                      [--replace-signatures] [--keep-checkpoints N|all]

`run` runs one block producer of a Starknet L1 development network: the real producer (relay,
sync, templates, signature verification, execution) with the devnet's parameters. A producer
does no proof of work: with --mining-listen it hands block candidates to the miners that call
its mining RPC, and has a block once one of them hands in a proof of work for one. A network
without a miner makes no blocks.

The miner is its own binary, `spq-miner` (`spq-miner --help`), and so is the transaction
simulator, `spq-tx-simulator` (`spq-tx-simulator --help`).

",
    network_rule!(),
    "\n",
    listen_and_peer_flags!(),
    "  --producer N          produce blocks, with the reward address made from N (1 or more);
                        without it the process only relays
",
    node_flags!(),
    "  --mining-listen ADDR  serve the mining calls for pool software on ADDR (ip:port):
                        POST /, behind HTTP basic authentication; without it there is no
                        such port. With none of the three credentials below, the cookie
                        file is written in the data directory
  --mining-user USER    with --mining-password, a user the mining calls accept. The
  --mining-password PW  password is on the command line, where other users of the machine
                        can read it: prefer --mining-auth or the cookie file. PW is the
                        next argument and does not start with --
  --mining-auth ENTRY   a user with a salted hash of its password, user:salt$hash as
                        Bitcoin Core's rpcauth and its rpcauth.py write it; may be repeated
  --mining-cookie-file PATH
                        write the cookie file at PATH: one line __cookie__:PASSWORD
                        with a password new at every start, readable by its owner alone
                        and removed at exit (default: .cookie in the data directory, when
                        there is no other credential). The path is this process's own:
                        two processes on one path replace each other's cookie
  --mining-target-name NAME
                        the name createauxblock answers the full target under: target
                        (default), or _target, the name Namecoin Core answers and some pool
                        software reads in its place
  --mining-no-auth      serve the mining calls to every caller, with no credential
",
    run_and_proof_flags!(),
);

/// The usage text of `spq-tx-simulator`.
pub const TX_SIMULATOR_USAGE: &str = concat!(
    "\
usage: spq-tx-simulator [--listen ADDR] [--peer ADDR]... [--txs-per-block N]
                        [--seed N] [--split-accounts] [--simulator-id N]
                        [--simulator-settings FILE] [--tx-simulator-accounts N]
                        [--data-dir DIR] [--block-interval-secs N] [--difficulty N]
                        [--fixed-difficulty] [--min-price N] [--scheme NAME[,NAME]]
                        [--network N] [--metrics-listen ADDR] [--api-listen ADDR]
                        [--status-secs N] [--run-secs N] [--verbose]
                        [--insecure-test-proofs | --no-proofs] [--replace-signatures]
                        [--keep-checkpoints N|all]

`spq-tx-simulator` runs the transaction simulator of a Starknet L1 development network: a node
that follows the chain, keeps no pool of other people's transactions, and sends fabricated
payments signed with keys anyone can derive. It funds its own workers from a shared genesis
source. Give each instance a stable, unique --simulator-id on the network.

",
    network_rule!(),
    "\n",
    listen_and_peer_flags!(),
    "  --txs-per-block N     payments to send per block interval, 1 to 1024 (default 5), spread
                        evenly over it and at most 6000 a minute. Each worker can send one
                        transaction per block
  --split-accounts      announce each account's payments to one producer only, the accounts
                        dealt out over the connected producers; the other producers learn
                        them from that one. Without it, to all connected producers
  --simulator-id N      unique stable instance number, 0 to 4294967295 (default 0)
  --tx-simulator-accounts N
                        active workers, 2 to 8192 (default 256)
  --simulator-settings FILE
                        reload active_accounts and target_tps from a JSON file.
                        Overrides --tx-simulator-accounts and --txs-per-block. Zero pauses load
  --seed N              seed of the fabricated payments (default 2026)
",
    node_flags!(),
    run_and_proof_flags!(),
);

/// A parsed command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Run a node: `spq-devnet run`'s, or the transaction simulator's.
    Run(Box<DevnetConfig>),
    /// Print the usage text.
    Help,
}

/// Why a command line was not understood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliError {
    /// No command was given.
    MissingCommand,
    /// The command is not one `spq-devnet` has.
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
    /// `--replace-signatures` with `--no-proofs`: the node would verify no proof to replace a
    /// signature by.
    ReplaceSignaturesWithoutProofs,
    /// `--keep-checkpoints` with `--no-proofs`: the node would verify no proof, and so keep
    /// no checkpoint.
    KeepCheckpointsWithoutProofs,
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
            Self::ReplaceSignaturesWithoutProofs => write!(
                formatter,
                "`--replace-signatures` needs a proof verifier, and `--no-proofs` gives none"
            ),
            Self::KeepCheckpointsWithoutProofs => write!(
                formatter,
                "`--keep-checkpoints` needs a proof verifier, and `--no-proofs` gives none"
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
        simulator: SimulatorConfig::default(),
        status_interval: Duration::from_secs(DEFAULT_STATUS_SECS),
        run_for: None,
        verbose: false,
        proof_format: Some(ProofFormat::Standard),
        replace_proven_signatures: false,
        checkpoint_cap: Some(DEFAULT_CHECKPOINT_CAP),
    }
}

/// Parses the arguments of `spq-devnet` after the program name, as the operating system passed
/// them. The miner and the transaction simulator are other binaries, whose command lines
/// [`crate::rpc_miner_config::parse_rpc_miner_args`] and [`parse_tx_simulator_args`] read.
///
/// # Errors
///
/// The first argument that is not UTF-8, or the first that is missing, unknown, malformed or
/// out of range.
pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Command, CliError> {
    let args = unicode_args(args)?;
    let Some((command, flags)) = args.split_first() else {
        return Err(CliError::MissingCommand);
    };
    match command.as_str() {
        "run" => parse_flags(Process::Producer, flags),
        "help" | "--help" | "-h" => Ok(Command::Help),
        other => Err(CliError::UnknownCommand(other.to_string())),
    }
}

/// Parses the arguments of `spq-tx-simulator` after the program name, as the operating system
/// passed them: its flags, with no command before them.
///
/// # Errors
///
/// As [`parse_args`], for a flag.
pub fn parse_tx_simulator_args(
    args: impl IntoIterator<Item = OsString>,
) -> Result<Command, CliError> {
    parse_flags(Process::TxSimulator, &unicode_args(args)?)
}

/// `args` as strings, once no error can show a mining password.
///
/// # Errors
///
/// What [`check_mining_password_placement`] refuses, then [`CliError::NotUnicode`] for the
/// first argument that is not UTF-8.
fn unicode_args(args: impl IntoIterator<Item = OsString>) -> Result<Vec<String>, CliError> {
    let args: Vec<OsString> = args.into_iter().collect();
    // Before any other error, which may show an argument.
    check_mining_password_placement(&args)?;
    args.into_iter()
        .map(|arg| {
            arg.into_string().map_err(|arg| CliError::NotUnicode {
                lossy: arg.to_string_lossy().into_owned(),
            })
        })
        .collect()
}

/// Parses the flags of `process`, the words after its command if it has one.
fn parse_flags(process: Process, flags: &[String]) -> Result<Command, CliError> {
    let tx_simulator = process == Process::TxSimulator;
    let mut config = default_config();
    if tx_simulator {
        // The transaction simulator's node keeps no pool of other people's transactions.
        config.relay_txs = false;
    }
    let mut txs_per_block = DEFAULT_TX_SIMULATOR_TXS_PER_BLOCK;
    let mut mining_flags = MiningFlags::default();
    let mut is_checkpoint_cap_given = false;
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
            "--simulator-id" if tx_simulator => RunFlag::SimulatorId,
            "--simulator-settings" if tx_simulator => RunFlag::SimulatorSettings,
            "--api-listen" => RunFlag::ApiListen,
            "--network" => RunFlag::Network,
            "--block-interval-secs" => RunFlag::BlockIntervalSecs,
            "--seed" if tx_simulator => RunFlag::Seed,
            "--metrics-listen" => RunFlag::MetricsListen,
            "--mining-listen" if producer => RunFlag::MiningListen,
            "--mining-user" if producer => RunFlag::MiningUser,
            "--mining-password" if producer => RunFlag::MiningPassword,
            "--mining-auth" if producer => RunFlag::MiningAuth,
            "--mining-cookie-file" if producer => RunFlag::MiningCookieFile,
            "--mining-target-name" if producer => RunFlag::MiningTargetName,
            "--keep-checkpoints" => RunFlag::KeepCheckpoints,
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
                txs_per_block = parse_in_range(flag, value, 1, MAX_TXS_PER_INTERVAL)?;
            }
            RunFlag::TxSimulatorAccounts => {
                config.simulator.num_accounts =
                    usize::try_from(parse_in_range(flag, value, 2, MAX_SIMULATOR_ACCOUNTS)?)
                        .expect("the simulator account limit fits");
            }
            RunFlag::SimulatorId => {
                config.simulator.id =
                    u32::try_from(parse_in_range(flag, value, 0, u64::from(u32::MAX))?)
                        .expect("checked against the simulator id limit");
            }
            RunFlag::SimulatorSettings => config.simulator.settings = Some(PathBuf::from(value)),
            RunFlag::ApiListen => config.api_listen = Some(parse_addr(flag, value)?),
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
            RunFlag::KeepCheckpoints => {
                config.checkpoint_cap = parse_checkpoint_cap(flag, value)?;
                is_checkpoint_cap_given = true;
            }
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
    if config.proof_format.is_none() {
        if is_checkpoint_cap_given {
            return Err(CliError::KeepCheckpointsWithoutProofs);
        }
        // A node with no verifier makes no checkpoint to keep or drop.
        config.checkpoint_cap = None;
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

/// What a command line runs: `spq-devnet run` or `spq-tx-simulator`.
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
    SimulatorId,
    SimulatorSettings,
    ApiListen,
    Network,
    BlockIntervalSecs,
    Seed,
    MetricsListen,
    MiningListen,
    MiningUser,
    MiningPassword,
    MiningAuth,
    MiningCookieFile,
    MiningTargetName,
    KeepCheckpoints,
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

/// The most checkpoints a node keeps that `value` of `flag` gives: a whole number within the
/// bounds of a cap, or `None` for [`KEEP_ALL_CHECKPOINTS`], a node that keeps them all.
fn parse_checkpoint_cap(flag: &str, value: &str) -> Result<Option<CheckpointCap>, CliError> {
    if value == KEEP_ALL_CHECKPOINTS {
        return Ok(None);
    }
    let [min, max] = [MIN_CHECKPOINT_CAP, MAX_CHECKPOINT_CAP]
        .map(|bound| u64::try_from(bound).expect("a bound on a count of checkpoints fits a u64"));
    let max_checkpoints = usize::try_from(parse_in_range(flag, value, min, max)?)
        .expect("at most the largest cap, which is a usize");
    Ok(Some(
        CheckpointCap::new(max_checkpoints).expect("within the bounds of a cap, checked above"),
    ))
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
