//! What a caller of the mining calls must present (design §6.8): a user and a password, as
//! HTTP basic authentication carries them.
//!
//! A credential is kept as the SHA-256 digest of `user:password`, never as the password, and
//! what a caller presents is hashed the same way before the two are compared in constant
//! time. The comparison's time then depends on the length of what was presented and on
//! nothing of the credential. Nothing here is logged or formatted.

use core::fmt;

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Why a user and a password are not a credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialError {
    /// The user has a `:`, which HTTP basic authentication reads as the end of the user.
    UserHasColon,
    /// The password is empty: an empty password is no password.
    EmptyPassword,
    /// The user, a colon and the password are more than
    /// [`MAX_USER_COLON_PASSWORD_BYTES`] bytes: no header that is read holds them.
    TooLong,
    /// There is no credential at all for authentication that is on.
    NoCredential,
}

impl fmt::Display for CredentialError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, formatter)
    }
}

impl std::error::Error for CredentialError {}

/// The most bytes of a user, a colon and a password together. It is the most whose base64
/// fits in the longest `Authorization` header the port reads
/// ([`crate::mining_http_layer::MAX_AUTHORIZATION_BYTES`]), so a credential that is accepted
/// here can be presented.
pub const MAX_USER_COLON_PASSWORD_BYTES: usize = 3_066;

/// A user and a password. It holds a digest of them only, and has no `Debug`.
#[derive(Clone)]
pub struct UserPassword {
    /// SHA-256 of `user:password`.
    digest: [u8; 32],
}

impl UserPassword {
    /// The credential of `user` with `password`.
    ///
    /// # Errors
    ///
    /// [`CredentialError::UserHasColon`], [`CredentialError::EmptyPassword`] or
    /// [`CredentialError::TooLong`].
    pub fn new(user: &str, password: &str) -> Result<Self, CredentialError> {
        if user.contains(':') {
            return Err(CredentialError::UserHasColon);
        }
        if password.is_empty() {
            return Err(CredentialError::EmptyPassword);
        }
        // A `str` is at most `isize::MAX` bytes, so the two lengths and the colon do not
        // overflow a `usize`.
        if user.len() + 1 + password.len() > MAX_USER_COLON_PASSWORD_BYTES {
            return Err(CredentialError::TooLong);
        }
        let mut hasher = Sha256::new();
        hasher.update(user.as_bytes());
        hasher.update(b":");
        hasher.update(password.as_bytes());
        Ok(Self {
            digest: hasher.finalize().into(),
        })
    }

    /// Whether `user_colon_password`, the bytes a caller presented, are this credential's
    /// `user:password`. Constant-time in the credential.
    fn accepts(&self, user_colon_password: &[u8]) -> subtle::Choice {
        let presented: [u8; 32] = Sha256::digest(user_colon_password).into();
        presented.ct_eq(&self.digest)
    }
}

/// The credentials the mining calls accept: at least one.
#[derive(Clone)]
pub struct MiningCredentials {
    user_passwords: Vec<UserPassword>,
}

impl MiningCredentials {
    /// The credentials `user_passwords`, any of which is accepted.
    ///
    /// # Errors
    ///
    /// [`CredentialError::NoCredential`] when there is none.
    pub fn new(user_passwords: Vec<UserPassword>) -> Result<Self, CredentialError> {
        if user_passwords.is_empty() {
            return Err(CredentialError::NoCredential);
        }
        Ok(Self { user_passwords })
    }

    /// Whether `user_colon_password`, the bytes a caller presented, are one of the
    /// credentials. Every credential is compared, whichever matches.
    pub fn accept(&self, user_colon_password: &[u8]) -> bool {
        let mut accepted = subtle::Choice::from(0);
        for user_password in &self.user_passwords {
            accepted |= user_password.accepts(user_colon_password);
        }
        accepted.into()
    }
}

/// Whether the mining calls ask their caller for a credential.
#[derive(Clone)]
pub enum MiningAuth {
    /// Every caller is served. For a port that only the operator's own machines reach.
    Off,
    /// A caller presents one of these by HTTP basic authentication.
    Required(MiningCredentials),
}

#[cfg(test)]
#[path = "mining_credential_test.rs"]
mod mining_credential_test;
