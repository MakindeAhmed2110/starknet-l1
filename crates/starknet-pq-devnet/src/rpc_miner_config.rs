//! What `spq-miner` is started with: a miner that is given its work over one producer's
//! mining RPC (design §6.8) and runs no node. The command line is read here, apart from
//! [`crate::cli`], which reads a node's.
//!
//! The credential is named as on the port that serves the calls: `--mining-user` with
//! `--mining-password`, or `--mining-cookie-file`, a file of one line, `user:password`, as
//! Bitcoin Core's `.cookie`, which the server of the calls writes for software on its machine.

use core::fmt;
use core::num::NonZeroU16;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use starknet_pq_miner::aux_rpc_credentials::{AuxRpcCredentials, CredentialsError};
use starknet_pq_miner::aux_rpc_endpoint::{AuxRpcEndpoint, EndpointError};
use starknet_pq_p2p::hash::Address;
use zeroize::Zeroizing;

use crate::cli::{CliError, DEFAULT_STATUS_SECS, MAX_STATUS_SECS, parse_addr, parse_in_range};

/// The usage text of `spq-miner`.
pub const USAGE: &str = "\
usage: spq-miner --reward-address HEX [--mining-rpc URL] [--threads N]
                 [--mining-user NAME --mining-password PASSWORD | --mining-cookie-file FILE]
                 [--metrics-listen ADDR] [--status-secs N] [--run-secs N] [--verbose]

`spq-miner` runs a miner of a Starknet L1 development network, which is no node: it asks the
node whose mining RPC is at --mining-rpc for work every second, does SHA-256d work for it
on a simulated Bitcoin block header, and hands in each proof it finds. Its blocks pay
--reward-address. Logs go to stderr, status lines to stdout. Ctrl-C or SIGTERM stops it.

  --mining-rpc URL      take work from the mining RPC at URL, an http URL (default
                        http://127.0.0.1:9550/, where a node with a data directory serves
                        it on the same machine; pass its cookie with --mining-cookie-file)
  --reward-address HEX  the address the miner's blocks pay: 64 hex digits, with or without
                        0x. Required
  --threads N           threads that hash, 1 to 65535 (default: one per core of the machine)
  --mining-user NAME, --mining-password PASSWORD
                        what to authenticate with at the mining RPC, both or neither. Other
                        users of the machine can read a command line
  --mining-cookie-file FILE
                        authenticate with the user and password in FILE, one line of
                        user:password, such as the cookie file the server of a mining RPC
                        writes. Read once, at the start: start the miner after that server.
                        Not with --mining-user
  --metrics-listen ADDR answer GET /metrics on ADDR (ip:port) with the miner's hashes, proofs
                        and failed polls in the Prometheus text format; without it there is
                        no metrics endpoint. Not authenticated: keep it inside the deployment
  --status-secs N       seconds between status lines, 1 to 3600 (default 5)
  --run-secs N          stop after N seconds, a year at most; 0 runs until Ctrl-C (default 0)
  --verbose             log at debug level";

/// The flag that names the mining RPC the miner is given its work by; [`DEFAULT_MINING_RPC`] without it.
const MINING_RPC_FLAG: &str = "--mining-rpc";

/// Where the miner takes work when no `--mining-rpc` is given: the mining RPC a node with a data
/// directory serves on the same machine (`DEFAULT_MINING_LISTEN`).
pub const DEFAULT_MINING_RPC: &str = "http://127.0.0.1:9550/";

/// The longest `--run-secs`: a year. It keeps the time the run ends within what a clock holds.
pub const MAX_RUN_SECS: u64 = 365 * 24 * 60 * 60;

/// The flag of the password.
const MINING_PASSWORD_FLAG: &str = "--mining-password";

/// The most bytes of a cookie file that are read. A producer's is 76 bytes.
pub const MAX_COOKIE_FILE_BYTES: usize = 1024;

/// What the miner authenticates with.
pub enum RpcMinerCredential {
    /// Nothing: the producer's authentication is turned off.
    None,
    /// The user and the password of the command line.
    UserAndPassword(AuxRpcCredentials),
    /// The user and the password in this file, read when the miner starts.
    CookieFile(PathBuf),
}

impl RpcMinerCredential {
    /// The credentials to send, read from the cookie file if that is what was named; `None`
    /// to send none.
    ///
    /// # Errors
    ///
    /// See [`CookieFileError`].
    pub fn into_credentials(self) -> Result<Option<AuxRpcCredentials>, CookieFileError> {
        match self {
            Self::None => Ok(None),
            Self::UserAndPassword(credentials) => Ok(Some(credentials)),
            Self::CookieFile(path) => credentials_of_cookie_file(&path).map(Some),
        }
    }
}

/// Shows which credential it is and nothing of it.
impl fmt::Debug for RpcMinerCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => write!(formatter, "None"),
            Self::UserAndPassword(_) => write!(formatter, "UserAndPassword(..)"),
            Self::CookieFile(path) => write!(formatter, "CookieFile({})", path.display()),
        }
    }
}

/// Why a cookie file gave no credentials. None shows any of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookieFileError {
    /// The file could not be read.
    Io(io::ErrorKind),
    /// The file is longer than [`MAX_COOKIE_FILE_BYTES`].
    TooLong,
    /// The file is not UTF-8.
    NotUnicode,
    /// The file has no colon between a user and a password.
    NoColon,
    Credentials(CredentialsError),
}

impl fmt::Display for CookieFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(formatter, "the cookie file could not be read: {kind}"),
            Self::TooLong => write!(
                formatter,
                "the cookie file is longer than {MAX_COOKIE_FILE_BYTES} bytes"
            ),
            Self::NotUnicode => write!(formatter, "the cookie file is not UTF-8"),
            Self::NoColon => write!(formatter, "the cookie file is not `user:password`"),
            Self::Credentials(error) => write!(formatter, "the cookie file's credentials: {error}"),
        }
    }
}

impl std::error::Error for CookieFileError {}

/// The credentials in the cookie file at `path`: `user:password`, with or without a line end.
fn credentials_of_cookie_file(path: &Path) -> Result<AuxRpcCredentials, CookieFileError> {
    let io_error = |error: io::Error| CookieFileError::Io(error.kind());
    let mut file = File::open(path).map_err(io_error)?;
    // One byte more than the bound, to tell a file at the bound from a longer one. The
    // buffer never moves, so the copy of the password is wiped with it.
    let mut file_bytes = Zeroizing::new([0u8; MAX_COOKIE_FILE_BYTES + 1]);
    let mut num_bytes = 0;
    while num_bytes < file_bytes.len() {
        match file.read(&mut file_bytes[num_bytes..]).map_err(io_error)? {
            0 => break,
            num_read => num_bytes += num_read,
        }
    }
    if num_bytes > MAX_COOKIE_FILE_BYTES {
        return Err(CookieFileError::TooLong);
    }
    let cookie =
        core::str::from_utf8(&file_bytes[..num_bytes]).map_err(|_| CookieFileError::NotUnicode)?;
    let cookie = cookie
        .strip_suffix('\n')
        .map_or(cookie, |line| line.strip_suffix('\r').unwrap_or(line));
    let (user, password) = cookie.split_once(':').ok_or(CookieFileError::NoColon)?;
    AuxRpcCredentials::from_user_and_password(user, password).map_err(CookieFileError::Credentials)
}

/// What the miner is started with.
#[derive(Debug)]
pub struct RpcMinerConfig {
    /// Where the producer serves its mining RPC.
    pub endpoint: AuxRpcEndpoint,
    pub credential: RpcMinerCredential,
    /// The address the blocks this miner finds pay.
    pub reward_address: Address,
    /// How many threads hash; `None` for one per core the machine gives the process.
    pub num_threads: Option<NonZeroU16>,
    /// Where to answer `GET /metrics`; `None` for no metrics endpoint.
    pub metrics_listen: Option<SocketAddr>,
    /// The time between two status lines.
    pub status_interval: Duration,
    /// How long the miner runs; `None` until it is interrupted.
    pub run_for: Option<Duration>,
    /// Whether to log at debug level.
    pub verbose: bool,
}

/// Why a command line starts no miner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RpcMinerCliError {
    /// A flag is unknown, lacks its value, or holds a number that is malformed or out of
    /// range; or an argument other than the password is not UTF-8.
    Cli(CliError),
    /// The value of `--mining-rpc` is not the URL of a mining RPC.
    MiningRpc(EndpointError),
    /// No `--reward-address`.
    MissingRewardAddress,
    /// The value of `--reward-address` is not 64 hex digits, with or without `0x` before
    /// them.
    NotARewardAddress { value: String },
    /// `--mining-user` without `--mining-password`.
    UserWithoutPassword,
    /// `--mining-password` without `--mining-user`.
    PasswordWithoutUser,
    /// `--mining-cookie-file` with a user and a password: one credential is sent.
    TwoCredentials,
    /// The value of `--mining-password` is not UTF-8. None of it is shown.
    PasswordNotUnicode,
    /// An argument is unknown, malformed or out of range on a command line that may hold a
    /// password where another argument is read: a flag before the password lost its value,
    /// or the password or a URL is joined to its flag, as in `--mining-password=…`. The
    /// argument is not shown.
    ArgumentNotShown,
    /// The user and the password are not basic-authentication credentials.
    Credentials(CredentialsError),
}

impl fmt::Display for RpcMinerCliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cli(error) => write!(formatter, "{error}"),
            Self::MiningRpc(error) => {
                write!(formatter, "`{MINING_RPC_FLAG}` needs an http URL: {error}")
            }
            Self::MissingRewardAddress => write!(
                formatter,
                "`--reward-address` is missing: a miner names the address its blocks pay"
            ),
            Self::NotARewardAddress { value } => write!(
                formatter,
                "`--reward-address` needs 64 hex digits, got `{value}`"
            ),
            Self::UserWithoutPassword => {
                write!(formatter, "`--mining-user` needs `--mining-password`")
            }
            Self::PasswordWithoutUser => {
                write!(formatter, "`--mining-password` needs `--mining-user`")
            }
            Self::TwoCredentials => write!(
                formatter,
                "`--mining-cookie-file` and `--mining-user` are two credentials: give one"
            ),
            Self::PasswordNotUnicode => write!(formatter, "`--mining-password` is not UTF-8"),
            Self::ArgumentNotShown => write!(
                formatter,
                "an argument is unknown, malformed or out of range; it is not shown, since it \
                 may hold a password. A flag takes its value as the next argument"
            ),
            Self::Credentials(error) => write!(
                formatter,
                "`--mining-user` and `--mining-password`: {error}"
            ),
        }
    }
}

impl std::error::Error for RpcMinerCliError {}

impl RpcMinerCliError {
    /// Whether the error's text holds an argument as it was given, other than the name of a
    /// flag this miner takes.
    const fn shows_an_argument(&self) -> bool {
        match self {
            Self::Cli(error) => !matches!(error, CliError::MissingValue { .. }),
            Self::NotARewardAddress { .. } => true,
            Self::MiningRpc(_)
            | Self::MissingRewardAddress
            | Self::UserWithoutPassword
            | Self::PasswordWithoutUser
            | Self::TwoCredentials
            | Self::PasswordNotUnicode
            | Self::ArgumentNotShown
            | Self::Credentials(_) => false,
        }
    }
}

impl From<CliError> for RpcMinerCliError {
    fn from(error: CliError) -> Self {
        Self::Cli(error)
    }
}

/// What this miner's command line asks for.
#[derive(Debug)]
pub enum RpcMinerCommand {
    /// Run the miner.
    Run(Box<RpcMinerConfig>),
    /// Print the usage text.
    Help,
}

/// The flags this miner takes with a value.
enum ValueFlag {
    MiningRpc,
    MiningUser,
    MiningPassword,
    MiningCookieFile,
    RewardAddress,
    Threads,
    MetricsListen,
    StatusSecs,
    RunSecs,
}

/// Parses `args`, the arguments after the program name. `--help` or `-h` anywhere asks for the
/// usage text, whatever else is there.
///
/// # Errors
///
/// See [`RpcMinerCliError`].
pub fn parse_rpc_miner_args(args: &[OsString]) -> Result<RpcMinerCommand, RpcMinerCliError> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(RpcMinerCommand::Help);
    }
    let may_hold_a_secret = args.iter().any(may_hold_a_secret);
    match parse_rpc_miner_config(args) {
        Ok(config) => Ok(RpcMinerCommand::Run(Box::new(config))),
        Err(error) if may_hold_a_secret && error.shows_an_argument() => {
            Err(RpcMinerCliError::ArgumentNotShown)
        }
        Err(error) => Err(error),
    }
}

fn parse_rpc_miner_config(args: &[OsString]) -> Result<RpcMinerConfig, RpcMinerCliError> {
    let mut endpoint = None;
    let mut user = None;
    let mut password = None;
    let mut cookie_file = None;
    let mut reward_address = None;
    let mut num_threads = None;
    let mut metrics_listen = None;
    let mut status_interval = Duration::from_secs(DEFAULT_STATUS_SECS);
    let mut run_for = None;
    let mut verbose = false;
    let mut flags = args.iter();
    while let Some(flag) = flags.next() {
        let flag = unicode(flag)?;
        if flag == "--verbose" {
            verbose = true;
            continue;
        }
        let value_flag = match flag {
            MINING_RPC_FLAG => ValueFlag::MiningRpc,
            "--mining-user" => ValueFlag::MiningUser,
            MINING_PASSWORD_FLAG => ValueFlag::MiningPassword,
            "--mining-cookie-file" => ValueFlag::MiningCookieFile,
            "--reward-address" => ValueFlag::RewardAddress,
            "--threads" => ValueFlag::Threads,
            "--metrics-listen" => ValueFlag::MetricsListen,
            "--status-secs" => ValueFlag::StatusSecs,
            "--run-secs" => ValueFlag::RunSecs,
            other => return Err(CliError::UnknownFlag(other.to_owned()).into()),
        };
        let value = flags.next().ok_or_else(|| CliError::MissingValue {
            flag: flag.to_owned(),
        })?;
        match value_flag {
            ValueFlag::MiningRpc => {
                // Not through `unicode`: a URL may hold a user and a password, and an error
                // about it shows none of it. A URL is ASCII.
                let url = value
                    .to_str()
                    .ok_or(RpcMinerCliError::MiningRpc(EndpointError::NotAUrl))?;
                endpoint =
                    Some(AuxRpcEndpoint::from_url(url).map_err(RpcMinerCliError::MiningRpc)?);
            }
            ValueFlag::MiningUser => user = Some(unicode(value)?),
            ValueFlag::MiningPassword => {
                // Not through `unicode`: an error about the password shows none of it.
                let value = value.to_str().ok_or(RpcMinerCliError::PasswordNotUnicode)?;
                // A flag in the password's place: the password is missing. As on the port
                // that serves the calls, no password starts with two dashes.
                if value.starts_with("--") {
                    return Err(CliError::MissingValue {
                        flag: flag.to_owned(),
                    }
                    .into());
                }
                password = Some(Zeroizing::new(value.to_owned()));
            }
            // A path need not be UTF-8.
            ValueFlag::MiningCookieFile => cookie_file = Some(PathBuf::from(value)),
            ValueFlag::RewardAddress => {
                reward_address = Some(parse_reward_address(unicode(value)?)?);
            }
            ValueFlag::Threads => {
                let threads = parse_in_range(flag, unicode(value)?, 1, u64::from(u16::MAX))?;
                let threads = u16::try_from(threads).expect("within the range just checked");
                num_threads = Some(NonZeroU16::new(threads).expect("the range starts at 1"));
            }
            ValueFlag::MetricsListen => metrics_listen = Some(parse_addr(flag, unicode(value)?)?),
            ValueFlag::StatusSecs => {
                status_interval =
                    Duration::from_secs(parse_in_range(flag, unicode(value)?, 1, MAX_STATUS_SECS)?);
            }
            ValueFlag::RunSecs => {
                let run_secs = parse_in_range(flag, unicode(value)?, 0, MAX_RUN_SECS)?;
                run_for = (run_secs > 0).then(|| Duration::from_secs(run_secs));
            }
        }
    }
    let credential = match (user, password, cookie_file) {
        (Some(_), None, _) => return Err(RpcMinerCliError::UserWithoutPassword),
        (None, Some(_), _) => return Err(RpcMinerCliError::PasswordWithoutUser),
        (Some(_), Some(_), Some(_)) => return Err(RpcMinerCliError::TwoCredentials),
        (Some(user), Some(password), None) => RpcMinerCredential::UserAndPassword(
            AuxRpcCredentials::from_user_and_password(user, &password)
                .map_err(RpcMinerCliError::Credentials)?,
        ),
        (None, None, Some(cookie_file)) => RpcMinerCredential::CookieFile(cookie_file),
        (None, None, None) => RpcMinerCredential::None,
    };
    Ok(RpcMinerConfig {
        endpoint: match endpoint {
            Some(endpoint) => endpoint,
            None => AuxRpcEndpoint::from_url(DEFAULT_MINING_RPC)
                .expect("the default mining RPC is an http URL"),
        },
        credential,
        reward_address: reward_address.ok_or(RpcMinerCliError::MissingRewardAddress)?,
        num_threads,
        metrics_listen,
        status_interval,
        run_for,
        verbose,
    })
}

/// Whether `arg` tells that the command line may hold a password where another argument is
/// read: it is the password's flag, or that flag or the URL's with more joined to it (a URL
/// may hold a user and a password), written with one dash or two; or it is itself a URL with
/// a user, wherever it stands.
fn may_hold_a_secret(arg: &OsString) -> bool {
    let arg = arg.to_string_lossy();
    let name_and_more = arg.trim_start_matches('-');
    let joined_to = |flag: &str| {
        name_and_more
            .strip_prefix(flag.trim_start_matches('-'))
            .is_some_and(|more| !more.is_empty())
    };
    let url_with_a_user = arg.contains("://") && arg.contains('@');
    url_with_a_user
        || arg.starts_with('-')
            && (name_and_more == MINING_PASSWORD_FLAG.trim_start_matches('-')
                || joined_to(MINING_PASSWORD_FLAG)
                || joined_to(MINING_RPC_FLAG))
}

fn unicode(arg: &OsString) -> Result<&str, CliError> {
    arg.to_str().ok_or_else(|| CliError::NotUnicode {
        lossy: arg.to_string_lossy().into_owned(),
    })
}

/// The address `value` writes: 64 hex digits, with or without `0x` before them.
fn parse_reward_address(value: &str) -> Result<Address, RpcMinerCliError> {
    let not_an_address = || RpcMinerCliError::NotARewardAddress {
        value: value.to_owned(),
    };
    let digits = value.strip_prefix("0x").unwrap_or(value).as_bytes();
    let (digit_pairs, odd_digit) = digits.as_chunks::<2>();
    let mut address_bytes = [0u8; 32];
    if digit_pairs.len() != address_bytes.len() || !odd_digit.is_empty() {
        return Err(not_an_address());
    }
    for (address_byte, [high_digit, low_digit]) in address_bytes.iter_mut().zip(digit_pairs) {
        let nibble = |digit: u8| char::from(digit).to_digit(16);
        let (Some(high), Some(low)) = (nibble(*high_digit), nibble(*low_digit)) else {
            return Err(not_an_address());
        };
        *address_byte = u8::try_from(high * 16 + low).expect("two hex digits are below 256");
    }
    Ok(Address::from(address_bytes))
}

#[cfg(test)]
#[path = "rpc_miner_config_test.rs"]
mod rpc_miner_config_test;
