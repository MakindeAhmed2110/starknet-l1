//! A signing key and the policy requested for its account. Only the key determines its address.

use ledger_core::{AccountDefinition, Address, SignatureScheme, SigningKey};
use zeroize::Zeroizing;

use crate::funded_account::{FundedDelays, funded_definition, funded_seed};
use crate::seed_key::{SeedKeyError, key_from_seed_hex};

pub struct WalletAccount {
    signing_key: SigningKey,
    definition: AccountDefinition,
}

impl WalletAccount {
    pub fn new(signing_key: SigningKey) -> Self {
        let definition = AccountDefinition::initial(signing_key.address());
        Self {
            signing_key,
            definition,
        }
    }

    /// Derive a funded key using the same round-robin order as the devnet. The
    /// global index sets the policy, while the per-scheme index selects the seed.
    ///
    /// # Panics
    ///
    /// If the scheme list is empty. The caller validates the network list.
    pub fn funded(
        network: u64,
        index: u64,
        schemes: &[SignatureScheme],
        delays: FundedDelays,
    ) -> Self {
        let num_schemes = u64::try_from(schemes.len()).expect("at most four signature schemes");
        let position =
            usize::try_from(index % num_schemes).expect("position is below the list length");
        let signing_key = funded_key(network, index / num_schemes, schemes[position]);
        let definition =
            funded_definition(index, signing_key.public_key().key_hash(), delays, || {
                funded_key(network, 0, schemes[0]).address()
            });
        Self {
            signing_key,
            definition,
        }
    }

    /// The account made in the wallet from `seed_hex` (`0x` and exactly `scheme`'s seed length
    /// in hex).
    ///
    /// # Errors
    ///
    /// What [`key_from_seed_hex`] returns.
    pub fn from_seed_hex(scheme: SignatureScheme, seed_hex: &str) -> Result<Self, SeedKeyError> {
        Ok(Self::new(key_from_seed_hex(scheme, seed_hex)?))
    }

    /// The requested guardian. The node reports whether this policy is in force.
    pub fn guardian(&self) -> Option<Address> {
        self.definition.guardian()
    }

    pub fn address(&self) -> Address {
        self.signing_key.address()
    }

    pub fn definition(&self) -> &AccountDefinition {
        &self.definition
    }

    /// The key that signs for the account.
    pub fn signing_key(&self) -> &SigningKey {
        &self.signing_key
    }
}

/// The key of funded account `index`.
fn funded_key(network: u64, index: u64, scheme: SignatureScheme) -> SigningKey {
    // A funded seed is public, but `from_seed` leaves wiping it to its caller all the same.
    let seed = Zeroizing::new(funded_seed(network, index, scheme));
    SigningKey::from_seed(scheme, &seed).expect("funded_seed gives a seed of the scheme's length")
}

#[cfg(test)]
#[path = "wallet_account_test.rs"]
mod wallet_account_test;
