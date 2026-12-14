//! A definition and a definition change read back from the views the wallet shows them in
//! ([`DefinitionView`], [`ChangeView`]): what the page sends to price a config change against
//! the account's config in force, and the change it asks to sign.

use std::fmt;

use ledger_core::{
    AccountDefinition, AccountDefinitionError, AccountDelays, AccountDelaysError, Address,
    BoundedVec, DefinitionChange, KeyHash, MAX_KEYS, MAX_WATCHTOWERS, RecoveryDelay,
};

use crate::hex_bytes::{HexError, parse_address, parse_digest};
use crate::transaction_view::{ChangeView, DefinitionView, GuardianChange, RecoveryChange};

/// Why a view gives no definition or no change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefinitionFieldError {
    /// Key hash `index` is not 32 bytes of hex.
    KeyHash { index: usize, error: HexError },
    /// Watchtower `index` is not an address.
    Watchtower { index: usize, error: HexError },
    /// The guardian is not an address.
    Guardian(HexError),
    /// `num_key_hashes` key hashes, above the most a definition lists.
    TooManyKeyHashes { num_key_hashes: usize },
    /// `num_watchtowers` watchtowers, above the most a definition names.
    TooManyWatchtowers { num_watchtowers: usize },
    /// The three delays are not in order.
    Delays(AccountDelaysError),
    /// The fields give no definition.
    Definition(AccountDefinitionError),
}

impl fmt::Display for DefinitionFieldError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyHash { index, error } => write!(formatter, "key hash {index}: {error}"),
            Self::Watchtower { index, error } => write!(formatter, "watchtower {index}: {error}"),
            Self::Guardian(error) => write!(formatter, "guardian: {error}"),
            Self::TooManyKeyHashes { num_key_hashes } => write!(
                formatter,
                "{num_key_hashes} key hashes, above the {MAX_KEYS} a definition lists"
            ),
            Self::TooManyWatchtowers { num_watchtowers } => write!(
                formatter,
                "{num_watchtowers} watchtowers, above the {MAX_WATCHTOWERS} a definition names"
            ),
            Self::Delays(error) => write!(formatter, "delays: {error}"),
            Self::Definition(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for DefinitionFieldError {}

/// The definition `view` shows.
///
/// # Errors
///
/// A [`DefinitionFieldError`] for the first field that is malformed, or for fields that give
/// no definition ([`AccountDefinition::new`]).
pub fn definition_from_view(
    view: &DefinitionView,
) -> Result<AccountDefinition, DefinitionFieldError> {
    let delays = AccountDelays::new(
        view.transfer_delay_seconds,
        view.owner_delay_seconds,
        view.recovery_delay_seconds
            .map_or(RecoveryDelay::Never, RecoveryDelay::After),
    )
    .map_err(DefinitionFieldError::Delays)?;
    let guardian = view
        .guardian
        .as_deref()
        .map(parse_address)
        .transpose()
        .map_err(DefinitionFieldError::Guardian)?;
    AccountDefinition::new(
        key_hashes(&view.key_hashes)?,
        view.threshold,
        delays,
        watchtowers(&view.watchtowers)?,
        guardian,
    )
    .map_err(DefinitionFieldError::Definition)
}

/// The change `view` shows. Whether it gives a config is the node's to judge, against the
/// account's config in force ([`AccountDefinition::with_change`]).
///
/// # Errors
///
/// A [`DefinitionFieldError`] for the first field that is malformed or over its cap.
pub fn change_from_view(view: &ChangeView) -> Result<DefinitionChange, DefinitionFieldError> {
    let key_hashes = view
        .key_hashes
        .as_deref()
        .map(|texts| {
            let num_key_hashes = texts.len();
            BoundedVec::new(key_hashes(texts)?)
                .map_err(|_| DefinitionFieldError::TooManyKeyHashes { num_key_hashes })
        })
        .transpose()?;
    let watchtowers = view
        .watchtowers
        .as_deref()
        .map(|texts| {
            let num_watchtowers = texts.len();
            BoundedVec::new(watchtowers(texts)?)
                .map_err(|_| DefinitionFieldError::TooManyWatchtowers { num_watchtowers })
        })
        .transpose()?;
    let guardian = match &view.guardian {
        None => None,
        Some(GuardianChange::Clear) => Some(None),
        Some(GuardianChange::Set(text)) => Some(Some(
            parse_address(text).map_err(DefinitionFieldError::Guardian)?,
        )),
    };
    Ok(DefinitionChange {
        key_hashes,
        threshold: view.threshold,
        transfer_delay_seconds: view.transfer_delay_seconds,
        owner_delay_seconds: view.owner_delay_seconds,
        recovery_delay: view.recovery_delay.as_ref().map(|delay| match delay {
            RecoveryChange::Never => RecoveryDelay::Never,
            RecoveryChange::After(seconds) => RecoveryDelay::After(*seconds),
        }),
        watchtowers,
        guardian,
    })
}

fn key_hashes(texts: &[String]) -> Result<Vec<KeyHash>, DefinitionFieldError> {
    if texts.len() > MAX_KEYS {
        return Err(DefinitionFieldError::TooManyKeyHashes {
            num_key_hashes: texts.len(),
        });
    }
    texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            parse_digest(text)
                .map(KeyHash)
                .map_err(|error| DefinitionFieldError::KeyHash { index, error })
        })
        .collect()
}

fn watchtowers(texts: &[String]) -> Result<Vec<Address>, DefinitionFieldError> {
    if texts.len() > MAX_WATCHTOWERS {
        return Err(DefinitionFieldError::TooManyWatchtowers {
            num_watchtowers: texts.len(),
        });
    }
    texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            parse_address(text).map_err(|error| DefinitionFieldError::Watchtower { index, error })
        })
        .collect()
}

#[cfg(test)]
#[path = "definition_fields_test.rs"]
mod definition_fields_test;
