//! The mining calls' port (design §6.8) as a process is told to serve it: where it listens
//! and what its callers present, from the command line.
//!
//! A node with a data directory serves it with no flag, as Bitcoin Core and Dogecoin Core serve
//! their RPC: on [`DEFAULT_MINING_LISTEN`], on localhost alone, to the callers that read its
//! cookie file. `--mining-listen` only moves it, and the other flags change who may call it.
//!
//! A credential is given in three ways, as Bitcoin Core takes them: a user and a password, a
//! user with a salted hash of its password (any number of them), and a cookie file the
//! process writes for itself. The cookie is written when its path is given, and when no
//! other credential is: then at `.cookie` in the data directory. A process with
//! authentication on and no credential, cookie path or data directory does not start.

use core::fmt;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};

use starknet_pq_api::aux_calls::TargetName;
use starknet_pq_api::mining_cookie::CookieFile;
use starknet_pq_api::mining_credential::{
    CredentialError, MiningAuth, MiningCredentials, SaltedHash, UserPassword,
};
use zeroize::Zeroizing;

/// Where a node serves the mining calls when no `--mining-listen` moves them: on localhost
/// alone, so that only a pool on the same machine (or in the same pod) reaches them.
pub const DEFAULT_MINING_LISTEN: SocketAddr =
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9550));

/// The cookie file's name in a data directory, as in Bitcoin Core.
const COOKIE_FILE_NAME: &str = ".cookie";

/// A password from the command line. It is not formatted, and is wiped when dropped. It is
/// `Clone` and comparable because the process's configuration is; no request is compared
/// with it.
#[derive(Clone, PartialEq, Eq)]
pub struct MiningPassword(Zeroizing<String>);

impl MiningPassword {
    pub fn new(password: &str) -> Self {
        Self(Zeroizing::new(password.to_string()))
    }
}

impl fmt::Debug for MiningPassword {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<password>")
    }
}

/// The mining calls' port of a process.
#[derive(Clone, PartialEq, Eq)]
pub struct MiningRpcConfig {
    /// Where the port listens.
    pub listen: SocketAddr,
    /// Whether a caller must present a credential. Without it everything below is empty.
    pub auth: bool,
    /// A user and its password.
    pub user_password: Option<(String, MiningPassword)>,
    /// Entries `user:salt$hash`, each of them one [`SaltedHash::parse`] takes.
    pub salted_hashes: Vec<String>,
    /// Where the cookie file is written; `None` writes it in the data directory, and only
    /// when there is no other credential.
    pub cookie_file: Option<PathBuf>,
    /// The name `createauxblock` answers the full target under.
    pub target_name: TargetName,
}

impl MiningRpcConfig {
    /// What the port's callers must present, and the cookie file if one is written: at
    /// `cookie_file` when that is given, else in `data_dir` when there is no other
    /// credential. Call it once the process holds its data directory and has bound the
    /// port, since dropping the returned file removes whatever is at its path.
    ///
    /// # Errors
    ///
    /// The cookie file could not be written. `InvalidInput` for a configuration that
    /// [`MiningFlags::into_config`] does not make (a credential that is none, or
    /// authentication off with a credential or a cookie path), and for one with no
    /// credential and no cookie path when `data_dir` is `None`.
    pub fn start_auth(
        &self,
        data_dir: Option<&Path>,
    ) -> io::Result<(MiningAuth, Option<CookieFile>)> {
        let invalid = |error: CredentialError| io::Error::new(io::ErrorKind::InvalidInput, error);
        if !self.auth {
            // A port that was given a credential is not served to every caller.
            if self.user_password.is_some()
                || !self.salted_hashes.is_empty()
                || self.cookie_file.is_some()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    MiningFlagsError::NoAuthWithCredential,
                ));
            }
            return Ok((MiningAuth::Off, None));
        }
        let mut user_passwords = Vec::new();
        if let Some((user, password)) = &self.user_password {
            user_passwords.push(UserPassword::new(user, &password.0).map_err(invalid)?);
        }
        let salted_hashes = self
            .salted_hashes
            .iter()
            .map(|entry| SaltedHash::parse(entry).map_err(invalid))
            .collect::<io::Result<Vec<_>>>()?;
        let cookie_path = match &self.cookie_file {
            Some(cookie_file) => Some(cookie_file.clone()),
            None if user_passwords.is_empty() && salted_hashes.is_empty() => Some(
                data_dir
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, MiningFlagsError::NoCredential)
                    })?
                    .join(COOKIE_FILE_NAME),
            ),
            None => None,
        };
        let cookie_file = match cookie_path {
            Some(cookie_path) => {
                let (cookie_file, cookie) = CookieFile::create(&cookie_path)?;
                user_passwords.push(cookie);
                Some(cookie_file)
            }
            None => None,
        };
        let credentials = MiningCredentials::new(user_passwords, salted_hashes).map_err(invalid)?;
        Ok((MiningAuth::Required(credentials), cookie_file))
    }
}

impl fmt::Debug for MiningRpcConfig {
    /// Without the password or the salted hashes.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MiningRpcConfig")
            .field("listen", &self.listen)
            .field("auth", &self.auth)
            .field("user", &self.user_password.as_ref().map(|(user, _)| user))
            .field("num_salted_hashes", &self.salted_hashes.len())
            .field("cookie_file", &self.cookie_file)
            .field("target_name", &self.target_name)
            .finish()
    }
}

/// Why the mining flags of a command line are not a configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MiningFlagsError {
    /// `--mining-user` without `--mining-password`.
    UserWithoutPassword,
    /// `--mining-password` without `--mining-user`.
    PasswordWithoutUser,
    /// `--mining-no-auth` with a credential or a cookie file.
    NoAuthWithCredential,
    /// The user and password, or a salted hash, are not a credential.
    Credential(CredentialError),
    /// Authentication is on with no credential, no cookie file and no data directory to
    /// write one in.
    NoCredential,
    /// The value of `--mining-target-name` is neither `target` nor `_target`.
    NotATargetName { value: String },
}

impl fmt::Display for MiningFlagsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UserWithoutPassword => {
                write!(formatter, "`--mining-user` needs `--mining-password`")
            }
            Self::PasswordWithoutUser => {
                write!(formatter, "`--mining-password` needs `--mining-user`")
            }
            Self::NoAuthWithCredential => write!(
                formatter,
                "`--mining-no-auth` goes with no credential and no cookie file"
            ),
            Self::Credential(error) => write!(formatter, "not a mining credential: {error}"),
            Self::NotATargetName { value } => write!(
                formatter,
                "`--mining-target-name` takes `target` or `_target`, not `{value}`"
            ),
            Self::NoCredential => write!(
                formatter,
                "the mining calls need a credential (`--mining-user` and `--mining-password`, \
                 or `--mining-auth`), a place for their cookie file (`--mining-cookie-file` or \
                 `--data-dir`), or `--mining-no-auth`"
            ),
        }
    }
}

impl std::error::Error for MiningFlagsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Credential(error) => Some(error),
            _ => None,
        }
    }
}

/// The mining flags of a command line, as they were read.
#[derive(Default)]
pub struct MiningFlags {
    pub listen: Option<SocketAddr>,
    pub user: Option<String>,
    pub password: Option<MiningPassword>,
    /// Entries `user:salt$hash`, as [`SaltedHash::parse`] takes them; checked by
    /// [`Self::into_config`].
    pub salted_hashes: Vec<String>,
    pub cookie_file: Option<PathBuf>,
    pub no_auth: bool,
    /// The value of `--mining-target-name`; checked by [`Self::into_config`].
    pub target_name: Option<String>,
}

impl MiningFlags {
    /// The configuration these flags are, for a process whose data directory is `data_dir`
    /// (`None` for a process that has none). With no `--mining-listen` the port is at
    /// [`DEFAULT_MINING_LISTEN`]. `None`, no port, when no flag is given and there is no data
    /// directory for the cookie file: a node kept in memory serves the mining calls only when
    /// told how.
    ///
    /// # Errors
    ///
    /// See [`MiningFlagsError`].
    pub fn into_config(
        self,
        data_dir: Option<&Path>,
    ) -> Result<Option<MiningRpcConfig>, MiningFlagsError> {
        let any_flag = self.listen.is_some()
            || self.user.is_some()
            || self.password.is_some()
            || !self.salted_hashes.is_empty()
            || self.cookie_file.is_some()
            || self.no_auth
            || self.target_name.is_some();
        if !any_flag && data_dir.is_none() {
            return Ok(None);
        }
        let listen = self.listen.unwrap_or(DEFAULT_MINING_LISTEN);
        let user_password = match (self.user, self.password) {
            (Some(user), Some(password)) => Some((user, password)),
            (Some(_), None) => return Err(MiningFlagsError::UserWithoutPassword),
            (None, Some(_)) => return Err(MiningFlagsError::PasswordWithoutUser),
            (None, None) => None,
        };
        let has_credential = user_password.is_some() || !self.salted_hashes.is_empty();
        if self.no_auth && (has_credential || self.cookie_file.is_some()) {
            return Err(MiningFlagsError::NoAuthWithCredential);
        }
        // Refused here, where they enter, though the credentials are made at the start.
        if let Some((user, password)) = &user_password {
            UserPassword::new(user, &password.0).map_err(MiningFlagsError::Credential)?;
        }
        for entry in &self.salted_hashes {
            SaltedHash::parse(entry).map_err(MiningFlagsError::Credential)?;
        }
        if !self.no_auth && !has_credential && self.cookie_file.is_none() && data_dir.is_none() {
            return Err(MiningFlagsError::NoCredential);
        }
        let target_name = match self.target_name {
            Some(value) => {
                TargetName::from_field(&value).ok_or(MiningFlagsError::NotATargetName { value })?
            }
            // A port that is told no name answers the default one.
            None => TargetName::default(),
        };
        Ok(Some(MiningRpcConfig {
            listen,
            auth: !self.no_auth,
            user_password,
            salted_hashes: self.salted_hashes,
            cookie_file: self.cookie_file,
            target_name,
        }))
    }
}

#[cfg(test)]
#[path = "mining_rpc_config_test.rs"]
mod mining_rpc_config_test;
