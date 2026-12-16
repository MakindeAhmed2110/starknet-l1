//! Check the public keys committed by a transaction against the accounts in force at
//! its position in the block. Both native and proof-backed verification need this check.

use core::fmt;

use crate::{
    Address, Delay, MAX_LOGICAL_KEYS, PolicyRef, PublicKey, RoleLists, SchemeSet,
    SignaturePosition, SignatureScheme, TripletIndex,
};

/// The signed choice of authorization rule. Alerts use the sender's watcher threshold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyAction {
    /// A row in the transfer list.
    Transfer(TripletIndex),
    /// A row in the configuration change list.
    ChangeConfig(TripletIndex),
    /// A watchtower signs using its own threshold.
    Alert,
}

/// Why the committed signers cannot authorize the action in the current state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignerError {
    /// The signed index has no row for the chosen action.
    MissingTriplet { index: u8, num_rows: usize },
    /// The sender cannot issue an alert.
    WatcherDisabled,
    /// The required guardian account was absent, different or the sender itself.
    WrongGuardian,
    /// The guardian's own policy prevents it from signing for another account.
    GuardianDisabled,
    /// The sender list does not have the required length.
    SenderCount { expected: u8, actual: usize },
    /// The guardian list does not have the required length.
    GuardianCount { expected: u8, actual: usize },
    /// The public key is absent or fails to derive the initial address.
    UnauthorizedKey(SignaturePosition),
    /// The scheme is disabled or another slot is selected for this logical key.
    WrongScheme(SignaturePosition),
    /// A preceding signature already counted for the same logical key.
    RepeatedKey(SignaturePosition),
}

impl fmt::Display for SignerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTriplet { index, num_rows } => write!(
                formatter,
                "triplet index {index} is out of range for {num_rows} rows"
            ),
            Self::WatcherDisabled => formatter.write_str("sender cannot issue alerts"),
            Self::WrongGuardian => formatter.write_str("missing or incorrect guardian account"),
            Self::GuardianDisabled => formatter.write_str("guardian has disabled this role"),
            Self::SenderCount { expected, actual } => write!(
                formatter,
                "expected {expected} sender signatures, got {actual}"
            ),
            Self::GuardianCount { expected, actual } => write!(
                formatter,
                "expected {expected} guardian signatures, got {actual}"
            ),
            Self::UnauthorizedKey(at) => write!(formatter, "unauthorized key at {at}"),
            Self::WrongScheme(at) => write!(formatter, "wrong scheme at {at}"),
            Self::RepeatedKey(at) => write!(formatter, "logical key already counted at {at}"),
        }
    }
}

impl std::error::Error for SignerError {}

impl RoleLists<PublicKey> {
    /// Checks authority after cryptographic verification. Supply the named guardian's
    /// account when the row requires it, including an explicit initial policy for an
    /// unconfigured guardian. The return value is the base delay before watcher effects.
    ///
    /// # Errors
    ///
    /// Rejects an absent row, a disabled role, a wrong count or any ineligible signer.
    pub fn authorize(
        &self,
        action: PolicyAction,
        sender: (Address, PolicyRef<'_>),
        guardian: Option<(Address, PolicyRef<'_>)>,
        enabled: SchemeSet,
        unsafe_schemes: &[SignatureScheme],
    ) -> Result<Delay, SignerError> {
        let policy = sender.1;
        let (rows, index) = match action {
            PolicyAction::Transfer(index) => (policy.transfer_triplets(), index),
            PolicyAction::ChangeConfig(index) => (policy.change_config_triplets(), index),
            PolicyAction::Alert => {
                let required = policy
                    .threshold_as_watcher()
                    .ok_or(SignerError::WatcherDisabled)?;
                self.check_counts(required, 0)?;
                check_role(
                    self.sender(),
                    SignaturePosition::Sender,
                    sender,
                    enabled,
                    unsafe_schemes,
                )?;
                return Ok(Delay::Zero);
            }
        };
        let row = rows
            .get(usize::from(index.get()))
            .ok_or(SignerError::MissingTriplet {
                index: index.get(),
                num_rows: rows.len(),
            })?;
        if row.guardian_required() {
            let account = guardian.ok_or(SignerError::WrongGuardian)?;
            if Some(account.0) != policy.guardian() || account.0 == sender.0 {
                return Err(SignerError::WrongGuardian);
            }
            let required = account
                .1
                .threshold_as_guardian()
                .ok_or(SignerError::GuardianDisabled)?;
            self.check_counts(row.owner_threshold(), required)?;
            check_role(
                self.guardian(),
                SignaturePosition::Guardian,
                account,
                enabled,
                unsafe_schemes,
            )?;
        } else {
            self.check_counts(row.owner_threshold(), 0)?;
        }
        check_role(
            self.sender(),
            SignaturePosition::Sender,
            sender,
            enabled,
            unsafe_schemes,
        )?;
        Ok(row.delay())
    }

    /// A surplus in either role cannot substitute for a missing signature in the other.
    fn check_counts(&self, sender_count: u8, guardian_count: u8) -> Result<(), SignerError> {
        if self.guardian().len() != usize::from(guardian_count) {
            return Err(SignerError::GuardianCount {
                expected: guardian_count,
                actual: self.guardian().len(),
            });
        }
        if self.sender().len() != usize::from(sender_count) {
            return Err(SignerError::SenderCount {
                expected: sender_count,
                actual: self.sender().len(),
            });
        }
        Ok(())
    }
}

/// The set of counted keys belongs to this signing account alone. Check selection before counting the
/// key, even if a different scheme for the same logical key also has a valid signature.
fn check_role(
    entries: &[PublicKey],
    position: fn(usize) -> SignaturePosition,
    (address, policy): (Address, PolicyRef<'_>),
    enabled: SchemeSet,
    unsafe_schemes: &[SignatureScheme],
) -> Result<(), SignerError> {
    let mut counted = [false; MAX_LOGICAL_KEYS as usize];
    for (offset, key) in entries.iter().enumerate() {
        let at = position(offset);
        if !enabled.contains(key.scheme()) {
            return Err(SignerError::WrongScheme(at));
        }
        let index = match policy {
            PolicyRef::Initial => {
                if key.address() != address {
                    return Err(SignerError::UnauthorizedKey(at));
                }
                0
            }
            PolicyRef::Stored(active) => {
                let (index, logical) = active
                    .keys()
                    .iter()
                    .enumerate()
                    .find(|(_, logical)| logical.slots().any(|slot| slot == key))
                    .ok_or(SignerError::UnauthorizedKey(at))?;
                if logical.select(enabled, unsafe_schemes) != Some(key) {
                    return Err(SignerError::WrongScheme(at));
                }
                index
            }
        };
        // A checked policy has at most MAX_LOGICAL_KEYS non-overlapping logical keys.
        if counted[index] {
            return Err(SignerError::RepeatedKey(at));
        }
        counted[index] = true;
    }
    Ok(())
}

#[cfg(test)]
#[path = "policy_authorization_test.rs"]
mod policy_authorization_test;
