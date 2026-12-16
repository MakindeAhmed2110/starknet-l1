//! Deterministic devnet accounts shared by the node and WebAssembly demo.

use ledger_core::{
    AccountPolicy, Address, BoundedVec, Delay, DomainTag, LedgerHash, LedgerHasher, LogicalKey,
    PublicKey, SignatureScheme, Triplet,
};

/// The one funded account with a guardian-only recovery row.
pub const RECOVERED_ACCOUNT_INDEX: u64 = 5;

/// Domain tag of a funded account's key seed, `H(tag, network id, index, counter)`, so that
/// networks differ in their genesis accounts.
pub const FUNDED_KEY_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-ACCOUNT/v0");

/// Whether funded account `index` is one whose transfers and owner's config changes wait
/// thirty minutes, for an account of index 3 modulo 4.
pub const fn has_long_delay(index: u64) -> bool {
    index % 4 == 3
}

/// Even accounts use the initial policy. Odd accounts require both roles for
/// transfers. Account five also permits a guardian-only key replacement.
pub fn funded_policy(
    index: u64,
    key: PublicKey,
    guardian: impl FnOnce() -> Address,
) -> AccountPolicy {
    if index.is_multiple_of(2) {
        return AccountPolicy::single_key(key);
    }
    let delay = if has_long_delay(index) {
        Delay::ThirtyMinutes
    } else {
        Delay::TenMinutes
    };
    let owner = LogicalKey::new(key, None).expect("one key slot");
    let transfer = Triplet::new(true, 1, delay).expect("one owner and a guardian");
    let mut changes = vec![Triplet::new(false, 1, delay).expect("one owner")];
    if index == RECOVERED_ACCOUNT_INDEX {
        changes.push(Triplet::new(true, 0, delay).expect("guardian recovery"));
    }
    AccountPolicy::new(
        BoundedVec::new(vec![owner]).expect("one owner key fits"),
        BoundedVec::new(vec![transfer]).expect("one transfer row fits"),
        BoundedVec::new(changes).expect("at most two change rows"),
        Some(guardian()),
        BoundedVec::new(vec![]).expect("empty watcher list"),
        Some(1),
        None,
    )
    .expect("the funded policy has one owner and one guardian")
}

/// The key seed of funded account `index` of the devnet with network id `network`, of
/// `scheme`'s seed length. Account `index` is the same account whatever the number of funded
/// accounts.
pub fn funded_seed(network: u64, index: u64, scheme: SignatureScheme) -> Vec<u8> {
    devnet_seed(FUNDED_KEY_TAG, network, index, scheme)
}

/// Concatenate seed blocks for the requested devnet domain and take the scheme's seed length.
pub fn devnet_seed(tag: DomainTag, network: u64, index: u64, scheme: SignatureScheme) -> Vec<u8> {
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
        let block = LedgerHasher::hash(tag, &preimage);
        seed.extend_from_slice(block.as_bytes());
        counter += 1;
    }
    seed.truncate(num_seed_bytes);
    seed
}
