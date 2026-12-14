//! A devnet's funded account, derived as `starknet-pq-devnet` derives it (`FundedAccounts`,
//! with `ChainParams::funded_seed`, `funded_salt` and `funded_definition`, private there): the
//! key seed is ledger-hash blocks of `(network id, index, counter)` under [`FUNDED_KEY_TAG`],
//! concatenated and cut to the scheme's seed length; the salt of the account's declaration is
//! the ledger hash of `(network id, index)` under [`FUNDED_SALT_TAG`]; and its definition is
//! [`funded_definition`]'s. The genesis state funds the address of that declaration.
//!
//! A copy, because the devnet crate pulls in tokio, which does not build for WebAssembly. The
//! tests check it against addresses the devnet's own tests pin too, so a change to either
//! derivation fails one of them. Once the derivation is in a crate without tokio, this copy
//! goes.

use ledger_core::{
    AccountDefinition, AccountDelays, Address, DomainTag, KeyHash, LedgerHash, LedgerHasher,
    RecoveryDelay, Salt, SignatureScheme,
};

/// Domain tag of a funded account's key seed: the devnet's `FUNDED_KEY_TAG`.
pub const FUNDED_KEY_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-ACCOUNT/v0");
/// Domain tag of the salt of a funded account's declaration: the devnet's `FUNDED_SALT_TAG`.
pub const FUNDED_SALT_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-ACCOUNT-SALT/v0");

/// The long delay of a funded account of index 3 modulo 4, in block intervals: the devnet's
/// `LONG_DELAY_BLOCK_INTERVALS`.
pub const LONG_DELAY_BLOCK_INTERVALS: u64 = 10;
/// The one funded account with recovery on: the devnet's `RECOVERED_ACCOUNT_INDEX`.
pub const RECOVERED_ACCOUNT_INDEX: u64 = 5;

/// What a devnet's funded accounts of odd index wait, which their declarations, and so their
/// addresses, hold: the network's block interval and the bounds on its transfer delays, as
/// the node reports them (`block_interval_secs`, and `min_transfer_delay_seconds` and
/// `max_transfer_delay_seconds` of `spq_getNetwork`'s `delay_params`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FundedDelays {
    pub block_interval_secs: u64,
    /// The shortest transfer delay an account with a guardian may set, which an account of
    /// index 1 modulo 4 waits.
    pub min_transfer_delay_secs: u64,
    pub max_transfer_delay_secs: u64,
}

impl FundedDelays {
    /// The long delay of an account of index 3 modulo 4: `ChainParams::long_delay_secs`,
    /// [`LONG_DELAY_BLOCK_INTERVALS`] block intervals held within the transfer delays.
    ///
    /// # Panics
    ///
    /// When the shortest transfer delay is above the longest, which no network reports.
    pub fn long_delay_secs(&self) -> u64 {
        self.block_interval_secs
            .saturating_mul(LONG_DELAY_BLOCK_INTERVALS)
            .clamp(self.min_transfer_delay_secs, self.max_transfer_delay_secs)
    }
}

/// The definition of funded account `index`, whose key hashes to `key_hash`, on a devnet of
/// `delays`: the devnet's `funded_definition`. One of even index is the key alone, with no
/// delay and no guardian. One of odd index has `guardian()`, account 0's address, as its
/// guardian, and its transfers and owner's changes wait the shortest transfer delay, or
/// [`FundedDelays::long_delay_secs`] at index 3 modulo 4; its guardian alone changes nothing,
/// but for [`RECOVERED_ACCOUNT_INDEX`], which its guardian alone may recover after its owner
/// delay, the shortest transfer delay.
pub fn funded_definition(
    index: u64,
    key_hash: KeyHash,
    delays: FundedDelays,
    guardian: impl FnOnce() -> Address,
) -> AccountDefinition {
    if index.is_multiple_of(2) {
        return AccountDefinition::single_key(key_hash);
    }
    let delay_secs = if index % 4 == 3 {
        delays.long_delay_secs()
    } else {
        delays.min_transfer_delay_secs
    };
    let recovery_delay = if index == RECOVERED_ACCOUNT_INDEX {
        RecoveryDelay::After(delays.min_transfer_delay_secs)
    } else {
        RecoveryDelay::Never
    };
    let delays = AccountDelays::new(delay_secs, delay_secs, recovery_delay).expect(
        "a delay of at most the longest transfer delay, which the caller holds to 365 days, is \
         within the bound, and the recovery delay, never or the owner delay, is in order",
    );
    AccountDefinition::new(vec![key_hash], 1, delays, vec![], Some(guardian()))
        .expect("one key at a threshold of 1, no watchtower and a guardian is a valid definition")
}

/// The key seed of funded account `index` of the devnet with network id `network`, of
/// `scheme`'s seed length. Account `index` is the same account whatever the number of funded
/// accounts.
pub fn funded_seed(network: u64, index: u64, scheme: SignatureScheme) -> Vec<u8> {
    let num_seed_bytes = scheme.seed_bytes();
    let mut seed = Vec::with_capacity(num_seed_bytes);
    let mut counter = 0u64;
    while seed.len() < num_seed_bytes {
        let preimage = [
            network.to_be_bytes(),
            index.to_be_bytes(),
            counter.to_be_bytes(),
        ]
        .concat();
        let block = LedgerHasher::hash(FUNDED_KEY_TAG, &preimage);
        seed.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    seed.truncate(num_seed_bytes);
    seed
}

/// The salt of the declaration of funded account `index` of the devnet with network id
/// `network`. It does not depend on the scheme.
pub fn funded_salt(network: u64, index: u64) -> Salt {
    let preimage = [network.to_be_bytes(), index.to_be_bytes()].concat();
    Salt(*LedgerHasher::hash(FUNDED_SALT_TAG, &preimage).as_bytes())
}

#[cfg(test)]
#[path = "funded_account_test.rs"]
pub(crate) mod funded_account_test;
