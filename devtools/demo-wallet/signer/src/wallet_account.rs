//! An account the wallet signs for: a signing key and the declaration that gives the account
//! its address. In the account design an address is the hash of a declaration, a definition
//! and a salt, not of a key (`ledger_core::AccountDeclaration`), and the account's first
//! action carries the declaration. An account made in the wallet is a single-key account: its
//! key signs alone, with no delay and no guardian. A devnet's funded account of odd index has
//! a guardian and a delay ([`funded_definition`]): its address is known, and the wallet does not
//! sign for it, since its transfers need the guardian's signature too.

use ledger_core::{
    AccountDeclaration, AccountDefinition, Address, Salt, SignatureScheme, SigningKey,
};
use zeroize::Zeroizing;

use crate::funded_account::{funded_definition, funded_salt, funded_seed, long_delay_secs};
use crate::seed_key::{SeedKeyError, key_from_seed_hex};

/// The salt of an account made in the wallet: 32 zero bytes. The wallet keeps one account per
/// key, so the salt has nothing to tell apart, and with a fixed one the stored seed alone
/// gives the account's address back. A devnet's funded accounts have the devnet's salts
/// instead ([`funded_salt`]).
pub const OWN_ACCOUNT_SALT: Salt = Salt([0; 32]);

/// A signing key with the declaration of the single-key account it signs for.
pub struct WalletAccount {
    signing_key: SigningKey,
    declaration: AccountDeclaration,
}

impl WalletAccount {
    /// The single-key account of `signing_key` under `salt`.
    pub fn new(signing_key: SigningKey, salt: Salt) -> Self {
        let declaration = AccountDeclaration {
            definition: AccountDefinition::single_key(signing_key.public_key().key_hash()),
            salt,
        };
        Self {
            signing_key,
            declaration,
        }
    }

    /// Funded account `index` of the devnet with network id `network`, whose accounts sign
    /// under `scheme` and whose blocks come every `block_interval_secs` seconds: the account
    /// the devnet's genesis state funds. One of odd index names account 0 as its guardian, so
    /// account 0's key is derived too.
    pub fn funded(
        network: u64,
        index: u64,
        scheme: SignatureScheme,
        block_interval_secs: u64,
    ) -> Self {
        let signing_key = funded_key(network, index, scheme);
        let definition = funded_definition(
            index,
            signing_key.public_key().key_hash(),
            long_delay_secs(block_interval_secs),
            // Account 0 is of even index: the key alone, whatever the block interval.
            || Self::new(funded_key(network, 0, scheme), funded_salt(network, 0)).address(),
        );
        Self {
            signing_key,
            declaration: AccountDeclaration {
                definition,
                salt: funded_salt(network, index),
            },
        }
    }

    /// The account made in the wallet from `seed_hex` (`0x` and exactly `scheme`'s seed length
    /// in hex), under [`OWN_ACCOUNT_SALT`].
    ///
    /// # Errors
    ///
    /// What [`key_from_seed_hex`] returns.
    pub fn from_seed_hex(scheme: SignatureScheme, seed_hex: &str) -> Result<Self, SeedKeyError> {
        Ok(Self::new(
            key_from_seed_hex(scheme, seed_hex)?,
            OWN_ACCOUNT_SALT,
        ))
    }

    /// The account's guardian, which co-signs its transfers; `None` for an account with none,
    /// which is every account the wallet signs for.
    pub fn guardian(&self) -> Option<Address> {
        self.declaration.definition.guardian()
    }

    /// The account's address: its declaration's.
    pub fn address(&self) -> Address {
        self.declaration.address()
    }

    /// The declaration the account's first action carries.
    pub fn declaration(&self) -> &AccountDeclaration {
        &self.declaration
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
