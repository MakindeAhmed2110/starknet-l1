//! What a caller of the mining calls must present (design §6.8): a user and a password, as
//! HTTP basic authentication carries them.
//!
//! The operator gives a credential as the user and the password themselves
//! ([`UserPassword`]), or as the user with a salted hash of the password ([`SaltedHash`]),
//! which is Bitcoin Core's `rpcauth` and keeps the password out of the configuration.
//!
//! No password is kept: the first kind is held as the SHA-256 digest of `user:password`, the
//! second as given. What a caller presents is hashed the same way before the comparison, which
//! is in constant time, so its time depends on the length of what was presented, on the
//! number of credentials and on the length of a salt, and on no password or hash. Nothing
//! here is logged or formatted.

use core::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Why a user and a password are not a credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialError {
    /// The user has a `:`, which HTTP basic authentication reads as the end of the user.
    UserHasColon,
    /// The password is empty: an empty password is no password.
    EmptyPassword,
    /// The user, a colon and the password, or the user of a salted hash and a colon, are
    /// more than [`MAX_USER_COLON_PASSWORD_BYTES`] bytes: no header that is read holds them.
    TooLong,
    /// There is no credential at all for authentication that is on.
    NoCredential,
    /// A salted hash is not `user:salt$hash` with a user without `:`, a salt that is not
    /// empty, and a hash of 64 lowercase hex digits.
    MalformedSaltedHash,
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

/// A user and a salted hash of its password, as Bitcoin Core's `rpcauth` option takes them
/// and its `share/rpcauth/rpcauth.py` makes them: `user:salt$hash`, where `hash` is
/// HMAC-SHA256 of the password, keyed with the text of `salt`, as 64 lowercase hex digits.
/// It has no `Debug`.
#[derive(Clone)]
pub struct SaltedHash {
    /// SHA-256 of the user.
    user_digest: [u8; 32],
    /// The salt as it was written: its text is the HMAC key, whatever it holds.
    salt: Vec<u8>,
    /// HMAC-SHA256 of the password under `salt`.
    password_mac: [u8; 32],
}

impl SaltedHash {
    /// The credential that `entry` is: `user:salt$hash`.
    ///
    /// # Errors
    ///
    /// [`CredentialError::MalformedSaltedHash`], or [`CredentialError::TooLong`] for a user
    /// that no header that is read holds, even with an empty password.
    pub fn parse(entry: &str) -> Result<Self, CredentialError> {
        let malformed = CredentialError::MalformedSaltedHash;
        let (user, salt_and_hash) = entry.split_once(':').ok_or(malformed)?;
        if user.len() >= MAX_USER_COLON_PASSWORD_BYTES {
            return Err(CredentialError::TooLong);
        }
        let (salt, hash) = salt_and_hash.split_once('$').ok_or(malformed)?;
        if salt.is_empty() || salt.contains(':') || hash.len() != 64 {
            return Err(malformed);
        }
        let mut password_mac = [0u8; 32];
        for (byte, digits) in password_mac.iter_mut().zip(hash.as_bytes().chunks(2)) {
            let [high, low] = digits else {
                return Err(malformed);
            };
            *byte = (lower_hex_digit(*high).ok_or(malformed)? << 4)
                | lower_hex_digit(*low).ok_or(malformed)?;
        }
        Ok(Self {
            user_digest: Sha256::digest(user.as_bytes()).into(),
            salt: salt.as_bytes().to_vec(),
            password_mac,
        })
    }

    /// Whether `user_colon_password`, the bytes a caller presented, are this credential's
    /// user and a password whose salted hash is this credential's. The password is all that
    /// follows the first colon. Constant-time in the credential.
    fn accepts(&self, user_colon_password: &[u8]) -> subtle::Choice {
        // Without a colon there is no password: the whole is compared as the user with an
        // empty password, and the missing colon refuses it at the end.
        let colon = user_colon_password.iter().position(|byte| *byte == b':');
        let (user, password) = match colon {
            Some(colon) => (
                &user_colon_password[..colon],
                &user_colon_password[colon + 1..],
            ),
            None => (user_colon_password, &[][..]),
        };
        let presented_user: [u8; 32] = Sha256::digest(user).into();
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.salt).expect("HMAC takes a key of any length");
        mac.update(password);
        let presented_mac: [u8; 32] = mac.finalize().into_bytes().into();
        presented_user.ct_eq(&self.user_digest)
            & presented_mac.ct_eq(&self.password_mac)
            & subtle::Choice::from(u8::from(colon.is_some()))
    }
}

/// The value of `digit`, one of `0` to `9` and `a` to `f`.
const fn lower_hex_digit(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

/// The credentials the mining calls accept: at least one.
#[derive(Clone)]
pub struct MiningCredentials {
    user_passwords: Vec<UserPassword>,
    salted_hashes: Vec<SaltedHash>,
}

impl MiningCredentials {
    /// The credentials `user_passwords` and `salted_hashes`, any of which is accepted.
    ///
    /// # Errors
    ///
    /// [`CredentialError::NoCredential`] when there is none.
    pub fn new(
        user_passwords: Vec<UserPassword>,
        salted_hashes: Vec<SaltedHash>,
    ) -> Result<Self, CredentialError> {
        if user_passwords.is_empty() && salted_hashes.is_empty() {
            return Err(CredentialError::NoCredential);
        }
        Ok(Self {
            user_passwords,
            salted_hashes,
        })
    }

    /// Whether `user_colon_password`, the bytes a caller presented, are one of the
    /// credentials. Every credential is compared, whichever matches.
    pub fn accept(&self, user_colon_password: &[u8]) -> bool {
        let mut accepted = subtle::Choice::from(0);
        for user_password in &self.user_passwords {
            accepted |= user_password.accepts(user_colon_password);
        }
        for salted_hash in &self.salted_hashes {
            accepted |= salted_hash.accepts(user_colon_password);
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
