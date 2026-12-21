//! A cookie file a miner authenticates with: one line, `user:password`, as Bitcoin Core's
//! `.cookie`, which the server of the mining calls writes for software on its machine.
//!
//! The server makes a new cookie at every start and removes it when it stops, so a client
//! given a cookie file reads it again for every call ([`AuxRpcClient::with_cookie_file`]): it
//! may start before the server has written the file, and it takes up the new password when the
//! server restarts.
//!
//! [`AuxRpcClient::with_cookie_file`]: crate::aux_rpc_client::AuxRpcClient::with_cookie_file

use core::fmt;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;

use zeroize::Zeroizing;

use crate::aux_rpc_credentials::{AuxRpcCredentials, CredentialsError};

/// The longest cookie file that is accepted, in bytes. A producer's is 75.
pub const MAX_COOKIE_FILE_BYTES: usize = 1024;

/// Why a cookie file gave no credentials. None shows any of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookieFileError {
    /// The file could not be read: not there yet, or not readable by this process.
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
///
/// # Errors
///
/// See [`CookieFileError`].
pub fn read_cookie_file(path: &Path) -> Result<AuxRpcCredentials, CookieFileError> {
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

#[cfg(test)]
#[path = "aux_rpc_cookie_file_test.rs"]
mod aux_rpc_cookie_file_test;
