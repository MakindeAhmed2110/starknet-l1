//! What every producer of a development network agrees on, derived from a few values: the
//! genesis header, the genesis accounts and their keys, the `NodeConfig` and the consensus
//! rules. Every number here is provisional.

use std::num::NonZeroU64;
use std::sync::Arc;

use ledger_core::{
    AccountDeclaration, AccountDefinition, AccountDelays, AlertDelays, Amount, BLOCK_GAS_LIMIT,
    DelayBounds, DelayParams, Encode, KeyHash, MAX_ALERT_STEPS, MAX_DELAY_BOUND_SECONDS,
    RecoveryDelay, Salt, SigningKey, TipCaps, WatchtowerWhitelist,
};
use starknet_pq_p2p::aux_pow::ChainId;
use starknet_pq_p2p::block::BlockHeader;
use starknet_pq_p2p::candidate_book::{CandidateCap, CandidateRefreshSecs};
use starknet_pq_p2p::compact_target::{CompactTarget, FULL_TARGET_BYTES, FullTarget};
use starknet_pq_p2p::config::{NodeConfig, ProducerConfig};
use starknet_pq_p2p::hash::{Address, BlockHash, DomainTag, ledger_hash};
use starknet_pq_p2p::merkle::tx_list_root;
use starknet_pq_p2p::pool::PoolLimits;
use starknet_pq_p2p::rules::BasePriceRule;
use starknet_pq_p2p::transaction::SignatureScheme;
use starknet_pq_p2p::units::{NetworkId, ProtocolVersion};
use starknet_pq_p2p::waiting::WaitingLimits;
use starknet_pq_wallet::wallet::WalletAccount;

use crate::devnet_rules::DevnetRules;
use crate::difficulty_adjustment::DifficultyAdjustment;

/// Domain tag of a funded account's key seed, `H(tag, network id, index, counter)`, so that
/// networks differ in their genesis accounts.
pub const FUNDED_KEY_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-ACCOUNT/v0");
/// Domain tag of the salt of a funded account's declaration, `H(tag, network id, index)`.
pub const FUNDED_SALT_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-ACCOUNT-SALT/v0");
/// Domain tag of the seed of the key a recovery of [`RECOVERED_ACCOUNT_INDEX`] installs,
/// `H(tag, network id, index, counter)` as a funded account's key seed is under
/// [`FUNDED_KEY_TAG`], so that anyone can derive it too.
pub const RECOVERY_KEY_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-RECOVERY-KEY/v0");
/// Domain tag of the digest of a network's genesis accounts in [`network_params`].
pub const GENESIS_ACCOUNTS_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-GENESIS-ACCOUNTS/v0");
/// Domain tag of the digest of a network's delay parameters in [`network_params`].
pub const DELAY_PARAMS_TAG: DomainTag = DomainTag::new("SNPQ/DEVNET-DELAY-PARAMS/v0");

/// The devnets' slot in a miner's aux Merkle tree ("SP"). No other merge-mined chain is known
/// to use it.
pub const CHAIN_ID: ChainId = ChainId(0x5350);
/// The one version of the peer protocol a devnet node speaks.
pub const PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::V5;
pub const BASE_PRICE: u64 = 1;
/// The reward minted per block, on top of the priority fees of its transactions.
pub const BLOCK_REWARD: u128 = 1_000_000;
pub const MAX_TXS_PER_BLOCK: usize = 1_024;
/// The least difficulty of a network, in expected hashes per block: about what the easiest
/// target a header may hold takes, which just under half of all hashes meet.
pub const MIN_DIFFICULTY: u64 = 2;

/// The block interval of a network that names none, in seconds.
pub const DEFAULT_BLOCK_INTERVAL_SECS: u64 = 10;
/// The longest block interval a network can have, in seconds: a day.
pub const MAX_BLOCK_INTERVAL_SECS: u64 = 86_400;
/// Blocks per difficulty adjustment: an hour of blocks a minute apart. Bitcoin's 2016 are two
/// weeks of its blocks; a devnet is watched for hours.
pub const DIFFICULTY_PERIOD_BLOCKS: u64 = 60;
pub const GENESIS_TIMESTAMP: u64 = 1_762_000_000;

/// How far ahead of a node's clock a block's timestamp may be, in seconds. A placeholder: it
/// must cover the clock disagreement between honest producers, which is not measured yet, and
/// every delay measured in block timestamps must be well above it.
pub const MAX_FUTURE_TIMESTAMP_SECS: u64 = 60;
/// The shortest transfer delay an account with a guardian may set, in seconds
/// (`MIN_TRANSFER_DELAY`): seconds, where a real network has hours, so that a flow on a devnet
/// can wait a delay out. It is below [`MAX_FUTURE_TIMESTAMP_SECS`], so a producer of a devnet
/// can skip a delay by stamping its block ahead; a network with something to protect sets it
/// well above.
pub const MIN_TRANSFER_DELAY_SECS: u64 = 2;
/// The longest transfer delay an account may set, in seconds (`MAX_TRANSFER_DELAY`): 7 days,
/// as on a real network, since a devnet gains nothing from a lower one. A placeholder.
pub const MAX_TRANSFER_DELAY_SECS: u64 = 7 * 24 * 60 * 60;
/// The longest owner delay and the longest recovery delay an account may set, in seconds
/// (`MAX_OWNER_DELAY`, `MAX_RECOVERY_DELAY`): 365 days, the longest any network allows.
pub const MAX_OWNER_DELAY_SECS: u64 = MAX_DELAY_BOUND_SECONDS;
/// The grid every due time is rounded up to, in seconds (`TIME_GRID`): one second, so that
/// rounding lengthens no delay of a devnet.
pub const TIME_GRID_SECS: u64 = 1;
/// The steps of the network's alerts, in seconds, the step of level 1 first: seconds, where
/// the requirements have 24 hours, 48 hours and 7 days, for the same reason. Each step is
/// longer than [`MIN_TRANSFER_DELAY_SECS`], so that an alert lengthens the wait of an account
/// with the shortest delay.
pub const ALERT_DELAYS_SECS: [u64; MAX_ALERT_STEPS] = [4, 6, 8];
/// The most a config change names as its priority fee per unit of gas, in base units
/// (`MAX_CONFIG_CHANGE_TIP`). A placeholder: the production value is open.
pub const MAX_CONFIG_CHANGE_TIP: u128 = 1_000;
/// The most an alert names as its priority fee per unit of gas, in base units
/// (`MAX_ALERT_TIP`). A placeholder: the production value is open.
pub const MAX_ALERT_TIP: u128 = 1_000;
/// The transfer delay and the owner delay of a funded account of index 1 modulo 4, in
/// seconds: the shortest an account with a guardian may set, so that its payments are released
/// a few seconds after the block that requests them.
pub const FUNDED_TRANSFER_DELAY_SECS: u64 = MIN_TRANSFER_DELAY_SECS;
/// The transfer delay and the owner delay of a funded account of index 3 modulo 4, in block
/// intervals ([`ChainParams::long_delay_secs`]): long enough that the network's wallet has a
/// block include the account's next transaction, a config change that cancels the account's
/// waiting transfer, before a block releases that transfer.
pub const LONG_DELAY_BLOCK_INTERVALS: u64 = 10;
/// The one funded account with recovery on: its guardian, account 0, may replace its key alone,
/// and the network's wallet has it do so once ([`crate::fake_payments::RECOVERY_NONCE`]). It
/// has the short delay, so that the recovery and the payments after it fit a smoke test, and it
/// is not account 1, whose address the demo wallet pins. A devnet of 6 accounts or more funds
/// it; in a smaller one no account has recovery on.
pub const RECOVERED_ACCOUNT_INDEX: u64 = 5;
// It has a guardian, and the short delay.
const _: () = assert!(RECOVERED_ACCOUNT_INDEX % 2 == 1 && !has_long_delay(RECOVERED_ACCOUNT_INDEX));
/// The recovery delay of [`RECOVERED_ACCOUNT_INDEX`], in seconds: its owner delay,
/// [`FUNDED_TRANSFER_DELAY_SECS`], the shortest recovery delay an account may set, since a
/// recovery delay is at least the owner delay.
pub const FUNDED_RECOVERY_DELAY_SECS: u64 = FUNDED_TRANSFER_DELAY_SECS;
/// The most funded accounts that are watchtowers ([`ChainParams::watchtower_indexes`]): enough for a
/// follower to name more than one, and for a test to raise and lower alerts of several at once.
pub const NUM_WATCHTOWERS: u64 = 3;
/// Accounts the genesis state funds when a network names no number, so that transactions can
/// be sent from the first block.
pub const DEFAULT_NUM_FUNDED_ACCOUNTS: u64 = 256;
/// The fewest accounts a network funds: a payment goes from one funded account to another.
pub const MIN_FUNDED_ACCOUNTS: u64 = 2;
/// The most accounts a network funds: more than a block holds payments. Every process
/// derives every key before it listens, about 45 ms of one core per key under
/// SLH-BLAKE2s-128s, and a pod that takes minutes to listen fails its liveness probe.
pub const MAX_FUNDED_ACCOUNTS: u64 = 1_024;
pub const FUNDED_BALANCE: u128 = 1_000_000_000_000_000;
pub const POOL_MAX_TXS: usize = 10_000;
pub const POOL_MAX_BYTES: usize = 1 << 27;
/// The most bytes of transactions held for pending blocks alone: 256 MiB. A full block is about
/// 565 fake payments under [`BLOCK_GAS_LIMIT`], about 4.5 MB signed under SLH-BLAKE2s-128s
/// (7,856-byte signatures), and a header sync fetches up to 16 (`max_blocks_in_flight_per_peer`)
/// blocks at once, about 72 MB of full ones: room for three syncing peers and the announced
/// pending blocks besides. Past it a sync can lose its far end and end early (design §4.5
/// step 8). Within the producer pods' 2 GiB beside the pool and redb's cache.
pub const HELD_MAX_BYTES: usize = 1 << 28;
/// A transaction stays in the pool for an hour at least.
pub const POOL_TX_TTL_SECS: u64 = 3_600;
/// And for this many block intervals at least, so that a network of long intervals does not
/// drop a transaction before a block is likely to take it.
pub const POOL_TX_TTL_INTERVALS: u64 = 60;
pub const REPLACE_BUMP_PERCENT: u64 = 10;
pub const WAITING_MAX_TXS: usize = 10_000;
/// A transaction stays in the waiting cache for this many block intervals: a few.
pub const WAITING_TTL_INTERVALS: u64 = 3;
pub const ACCOUNT_CACHE_SIZE: usize = 100_000;
/// An inbound peer is asked for a transaction this long after it announced it (design §2.2
/// step 3). A placeholder: Bitcoin waits 2 seconds.
pub const INBOUND_TX_REQUEST_DELAY_MILLIS: u64 = 300;
/// Transactions enter a template as soon as they arrive.
pub const MATURITY_SECS: u64 = 0;
pub const REBUILD_INTERVAL_SECS: u64 = 1;

/// A development network: its id, the expected number of hashes its first blocks take, the
/// signature scheme of its accounts, how many accounts its genesis state funds, its block
/// interval, and whether the difficulty is adjusted to hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChainParams {
    pub network: NetworkId,
    /// Expected hashes per block at the genesis block's target, at least [`MIN_DIFFICULTY`].
    /// With a difficulty adjustment it is where the difficulty starts.
    pub difficulty: u64,
    pub scheme: SignatureScheme,
    /// Accounts the genesis state funds, [`MIN_FUNDED_ACCOUNTS`] to [`MAX_FUNDED_ACCOUNTS`].
    /// An account has one transaction waiting for a block at a time, so this is also the most
    /// transactions of the network's wallet a block can hold.
    pub num_funded_accounts: u64,
    /// The block interval, in seconds, at least 1. The timeouts are multiples of it: how
    /// long a transaction waits aside, when a pending block is forgotten, when the wallet
    /// announces again. With a difficulty adjustment the network holds it; without one the
    /// difficulty and the hash rate decide the real interval, and this should be set to what
    /// they give.
    pub block_interval_secs: u64,
    /// Blocks per difficulty adjustment, at least 2; `None` keeps the difficulty fixed at
    /// `difficulty`.
    pub difficulty_period_blocks: Option<u64>,
}

/// The accounts a devnet's genesis state funds, with their signing keys: a devnet account's
/// key is derived from the network id, so anyone can sign for it. Deriving the keys takes a
/// moment under the hash-based schemes, so this is built once and shared.
///
/// Each account is the one its declaration declares ([`funded_definition`]), under a salt
/// derived from the network id and the index: its key signs alone, and every other account,
/// those of odd index, has account 0 as its guardian and transfers that wait
/// [`FUNDED_TRANSFER_DELAY_SECS`], or [`ChainParams::long_delay_secs`] for those of index 3
/// modulo 4. Account [`RECOVERED_ACCOUNT_INDEX`] alone has recovery on, and a recovery key
/// anyone can derive too. The genesis state funds the declaration's address, and the account's
/// first transaction carries the declaration.
pub struct FundedAccounts {
    keys: Vec<Arc<SigningKey>>,
    /// The declaration of each account, in account order.
    declarations: Vec<AccountDeclaration>,
    /// The key a recovery of account [`RECOVERED_ACCOUNT_INDEX`] installs; `None` when the
    /// network does not fund that account.
    recovery_key: Option<Arc<SigningKey>>,
}

impl FundedAccounts {
    /// The `params.num_funded_accounts` accounts of `params`' network. Account `index` is the
    /// same account whatever the number of accounts. The keys are derived on every core the
    /// process may use: under the hash-based schemes one takes tens of milliseconds. The
    /// recovery key is derived as a funded key is, from `H(RECOVERY_KEY_TAG, network id,
    /// RECOVERED_ACCOUNT_INDEX, counter)`.
    pub fn new(params: &ChainParams) -> Self {
        let key = |index: u64| {
            let seed = params.funded_seed(index);
            let key = SigningKey::from_seed(params.scheme, &seed)
                .expect("the seed has the scheme's length");
            Arc::new(key)
        };
        let num_accounts = params.num_funded_accounts;
        let num_threads = std::thread::available_parallelism()
            .map_or(1, |parallelism| parallelism.get() as u64)
            .min(num_accounts.max(1));
        // Thread `thread` derives the accounts `thread`, `thread + num_threads`, and so on.
        let per_thread: Vec<Vec<Arc<SigningKey>>> = std::thread::scope(|scope| {
            let derivations: Vec<_> = (0..num_threads)
                .map(|thread| {
                    let key = &key;
                    scope.spawn(move || {
                        (thread..num_accounts)
                            .step_by(num_threads as usize)
                            .map(key)
                            .collect()
                    })
                })
                .collect();
            derivations
                .into_iter()
                .map(|derivation| derivation.join().expect("deriving a key does not panic"))
                .collect()
        });
        let keys: Vec<Arc<SigningKey>> = (0..num_accounts)
            .map(|index| {
                let thread = (index % num_threads) as usize;
                let position = (index / num_threads) as usize;
                Arc::clone(&per_thread[thread][position])
            })
            .collect();
        let mut declarations: Vec<AccountDeclaration> = Vec::with_capacity(keys.len());
        for (index, key) in (0..num_accounts).zip(&keys) {
            // Account 0 is declared first, and only an account of odd index, past it, reads it.
            let guardian = || declarations[0].address();
            let definition = funded_definition(
                index,
                key.public_key().key_hash(),
                params.long_delay_secs(),
                guardian,
            );
            declarations.push(AccountDeclaration {
                definition,
                salt: params.funded_salt(index),
            });
        }
        let recovery_key = (RECOVERED_ACCOUNT_INDEX < num_accounts).then(|| {
            let seed = params.seed(RECOVERY_KEY_TAG, RECOVERED_ACCOUNT_INDEX);
            let key = SigningKey::from_seed(params.scheme, &seed)
                .expect("the seed has the scheme's length");
            Arc::new(key)
        });
        Self {
            keys,
            declarations,
            recovery_key,
        }
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The signing key of account `index`.
    pub fn key(&self, index: usize) -> &SigningKey {
        &self.keys[index]
    }

    /// The key a recovery of account `index` installs: `None` but for
    /// [`RECOVERED_ACCOUNT_INDEX`] when the network funds it.
    pub fn recovery_key(&self, index: usize) -> Option<&SigningKey> {
        self.recovery_key
            .as_deref()
            .filter(|_| index as u64 == RECOVERED_ACCOUNT_INDEX)
    }

    /// The address of account `index`: the address of its declaration.
    pub fn address(&self, index: usize) -> Address {
        self.declarations[index].address()
    }

    /// The declaration of account `index`: its definition ([`funded_definition`]), with the
    /// salt `H(FUNDED_SALT_TAG, network id, index)`.
    pub fn declaration(&self, index: usize) -> &AccountDeclaration {
        &self.declarations[index]
    }

    /// The accounts as the wallet that pays from them takes them, in account order: each
    /// key, shared, with its declaration, and for one of odd index account 0 as the guardian
    /// whose key co-signs its payments; for [`RECOVERED_ACCOUNT_INDEX`] also its recovery key
    /// ([`Self::recovery_key`]), which the wallet signs with once a recovery is in force.
    pub fn wallet_accounts(&self) -> Vec<WalletAccount> {
        let mut accounts: Vec<WalletAccount> = Vec::with_capacity(self.keys.len());
        for (index, (key, declaration)) in self.keys.iter().zip(&self.declarations).enumerate() {
            let account = match accounts.first() {
                Some(guardian) if declaration.definition.guardian().is_some() => {
                    let account = WalletAccount::with_guardian(
                        Arc::clone(key),
                        declaration.clone(),
                        guardian,
                    )
                    .expect(
                        "a funded account with a guardian lists its key alone, at a threshold \
                         of 1, and names account 0",
                    );
                    match &self.recovery_key {
                        Some(recovery_key) if index as u64 == RECOVERED_ACCOUNT_INDEX => account
                            .with_recovery_key(Arc::clone(recovery_key))
                            .expect("the recovered account has a guardian and a recovery delay"),
                        _ => account,
                    }
                }
                _ => WalletAccount::new(Arc::clone(key), declaration.clone()).expect(
                    "a funded account of even index lists its key alone, at a threshold of 1, \
                     and names no guardian",
                ),
            };
            accounts.push(account);
        }
        accounts
    }

    /// The state after genesis: every account holds [`FUNDED_BALANCE`].
    pub fn genesis_accounts(&self) -> Vec<(Address, u128)> {
        self.declarations
            .iter()
            .map(|declaration| (declaration.address(), FUNDED_BALANCE))
            .collect()
    }
}

/// Whether funded account `index` is one whose transfers and owner's config changes wait
/// [`ChainParams::long_delay_secs`]: one of index 3 modulo 4.
pub const fn has_long_delay(index: u64) -> bool {
    index % 4 == 3
}

/// The definition of funded account `index`, whose key has the hash `key_hash`. The key signs
/// alone, and no watchtower is named. An account of even index transfers at once and has no
/// guardian. One of odd index has `guardian()`, account 0's address, as its guardian; its
/// transfers and its owner's config changes wait [`FUNDED_TRANSFER_DELAY_SECS`], or
/// `long_delay_secs` seconds if it [`has_long_delay`], and its guardian alone changes nothing,
/// but for [`RECOVERED_ACCOUNT_INDEX`], which its guardian alone may recover after
/// [`FUNDED_RECOVERY_DELAY_SECS`].
fn funded_definition(
    index: u64,
    key_hash: KeyHash,
    long_delay_secs: u64,
    guardian: impl FnOnce() -> Address,
) -> AccountDefinition {
    if index.is_multiple_of(2) {
        return AccountDefinition::single_key(key_hash);
    }
    let delay_secs = if has_long_delay(index) {
        long_delay_secs
    } else {
        FUNDED_TRANSFER_DELAY_SECS
    };
    let recovery_delay = if index == RECOVERED_ACCOUNT_INDEX {
        RecoveryDelay::After(FUNDED_RECOVERY_DELAY_SECS)
    } else {
        RecoveryDelay::Never
    };
    let delays = AccountDelays::new(delay_secs, delay_secs, recovery_delay).expect(
        "a delay of at most the longest transfer delay is within the bound, and the recovery \
         delay, never or the owner delay, is in order",
    );
    AccountDefinition::new(vec![key_hash], 1, delays, vec![], Some(guardian()))
        .expect("one key at a threshold of 1, no watchtower and a guardian is a valid definition")
}

impl ChainParams {
    /// The genesis block's target: `(2^256 - 1) / difficulty` rounded down to the compact
    /// form, which a hash meets with a probability of `1 / difficulty` or just under.
    ///
    /// # Panics
    ///
    /// When `difficulty` is below [`MIN_DIFFICULTY`], which the command line refuses.
    pub fn target(&self) -> CompactTarget {
        assert!(
            self.difficulty >= MIN_DIFFICULTY,
            "a difficulty is at least {MIN_DIFFICULTY}"
        );
        let difficulty = NonZeroU64::new(self.difficulty).expect("a difficulty is at least 2");
        let full = FullTarget::from_be_bytes([0xff; FULL_TARGET_BYTES])
            .mul_div(1, difficulty)
            .expect("a quotient is at most its dividend");
        // At a difficulty of 2 the quotient is 2^255 - 1, whose three most significant bytes
        // are the easiest target's: taking the easiest is rounding down to the compact form.
        // No difficulty takes the quotient below 2^192, so it is above the hardest target.
        full.min(FullTarget::EASIEST)
            .to_compact_rounded_down()
            .expect("the target of a difficulty from 2 to 2^64 - 1 is in range")
    }

    /// The transfer delay and the owner delay of a funded account that [`has_long_delay`], in
    /// seconds: [`LONG_DELAY_BLOCK_INTERVALS`] block intervals, and at most
    /// [`MAX_TRANSFER_DELAY_SECS`], the longest the network allows, which a block interval
    /// of 16.8 hours (60,480 seconds) or more reaches. A block interval of at least 1 second
    /// puts it above [`MIN_TRANSFER_DELAY_SECS`].
    pub fn long_delay_secs(&self) -> u64 {
        // The `min` is the rule. The product saturates only far above the bound, so the
        // result is exact.
        self.block_interval_secs
            .saturating_mul(LONG_DELAY_BLOCK_INTERVALS)
            .min(MAX_TRANSFER_DELAY_SECS)
    }

    /// The genesis block: no parent, no transactions, no reward; the starting target and base
    /// price. The network id is in its reward address, so that networks differ in their
    /// genesis hash.
    pub fn genesis(&self) -> BlockHeader {
        BlockHeader {
            parent_hash: BlockHash::default(),
            tx_list_commitment: tx_list_root(&[]),
            release_commitment: starknet_pq_p2p::release_outcome::release_commitment(&[]),
            gas: 0,
            base_price: BASE_PRICE,
            reward_address: reward_address(self.network.0),
            timestamp: GENESIS_TIMESTAMP,
            difficulty_target: self.target(),
        }
    }

    /// The funded accounts that are the network's watchtowers, the only accounts whose alerts
    /// the network takes and the only ones a config may name as watchtowers: up to
    /// [`NUM_WATCHTOWERS`] accounts of even index just below the last account of even index,
    /// highest first, account 0 left out (504, 506 and 508 of 512). A devnet of 5 to 8
    /// accounts has fewer, and one of 2 to 4 has none. An account of even index
    /// signs alone ([`funded_definition`]), so its key alone sends its alerts, and anyone can
    /// derive it. They are at the top of the funded range, which the network's wallet leaves
    /// to people when it runs with `--wallet-accounts` below the funded count, so a person who
    /// raises an alert does not race that wallet for the account's nonce. The last even one is
    /// left out: the demo wallet's faucet.
    pub fn watchtower_indexes(&self) -> Vec<u64> {
        let last_even = self.num_funded_accounts.saturating_sub(1) & !1;
        (1..=NUM_WATCHTOWERS)
            .filter_map(|step| last_even.checked_sub(2 * step))
            .filter(|&index| index > 0)
            .collect()
    }

    /// The addresses of [`Self::watchtower_indexes`]: those of their declarations, which the
    /// genesis state funds. Only those keys are derived, not every funded account's.
    pub fn watchtowers(&self) -> Vec<Address> {
        self.watchtower_indexes()
            .into_iter()
            .map(|index| {
                let key = SigningKey::from_seed(self.scheme, &self.funded_seed(index))
                    .expect("a funded seed has the scheme's length");
                let definition = funded_definition(
                    index,
                    key.public_key().key_hash(),
                    self.long_delay_secs(),
                    || {
                        unreachable!(
                            "a watchtower's index is even, and such an account names no guardian"
                        )
                    },
                );
                AccountDeclaration {
                    definition,
                    salt: self.funded_salt(index),
                }
                .address()
            })
            .collect()
    }

    /// The network's rules of delayed actions ([`delay_params`]), with [`Self::watchtowers`] on
    /// its whitelist.
    pub fn delay_params(&self) -> DelayParams {
        let mut watchtowers = self.watchtowers();
        watchtowers.sort();
        let whitelist = WatchtowerWhitelist::new(&watchtowers).expect(
            "at most NUM_WATCHTOWERS distinct addresses, sorted, below the whitelist's capacity",
        );
        delay_params(whitelist)
    }

    /// The key seed of funded account `index`, of the scheme's seed length.
    fn funded_seed(&self, index: u64) -> Vec<u8> {
        self.seed(FUNDED_KEY_TAG, index)
    }

    /// A key seed of account `index` under `tag`, of the scheme's seed length: the blocks
    /// `H(tag, network id, index, counter)` for a counter from 0, concatenated and cut.
    fn seed(&self, tag: DomainTag, index: u64) -> Vec<u8> {
        let mut seed = Vec::new();
        let mut counter = 0u64;
        while seed.len() < self.scheme.seed_bytes() {
            let block = ledger_hash(
                tag,
                &[
                    &self.network.0.to_be_bytes(),
                    &index.to_be_bytes(),
                    &counter.to_be_bytes(),
                ],
            );
            seed.extend_from_slice(block.as_bytes());
            counter += 1;
        }
        seed.truncate(self.scheme.seed_bytes());
        seed
    }

    /// The salt of funded account `index`'s declaration.
    fn funded_salt(&self, index: u64) -> Salt {
        let digest = ledger_hash(
            FUNDED_SALT_TAG,
            &[&self.network.0.to_be_bytes(), &index.to_be_bytes()],
        );
        Salt(*digest.as_bytes())
    }

    /// How the target follows the block times; `None` for a fixed difficulty.
    pub const fn difficulty_adjustment(&self) -> Option<DifficultyAdjustment> {
        match self.difficulty_period_blocks {
            Some(period_blocks) => Some(DifficultyAdjustment {
                block_interval_secs: self.block_interval_secs,
                period_blocks,
            }),
            None => None,
        }
    }

    pub fn rules(&self) -> DevnetRules {
        DevnetRules {
            chain_id: CHAIN_ID,
            start_target: self.target(),
            difficulty_adjustment: self.difficulty_adjustment(),
            base_price: BasePriceRule::constant(
                NonZeroU64::new(BASE_PRICE).expect("the devnet's base price is positive"),
            ),
            reward: BLOCK_REWARD,
        }
    }

    /// The configuration of a node with `genesis_accounts` as the state after genesis. With
    /// `relay_txs` it keeps a transaction pool and peers announce transactions to it; a
    /// producer when `producer` is given.
    pub fn node_config(
        &self,
        genesis_accounts: Vec<(Address, u128)>,
        relay_txs: bool,
        producer: Option<ProducerConfig>,
    ) -> NodeConfig {
        NodeConfig {
            network: self.network,
            relay_txs,
            min_version: PROTOCOL_VERSION,
            max_version: PROTOCOL_VERSION,
            genesis: self.genesis(),
            genesis_accounts,
            signature_scheme: self.scheme,
            block_gas_limit: BLOCK_GAS_LIMIT,
            delay_params: self.delay_params(),
            max_txs_per_block: MAX_TXS_PER_BLOCK,
            max_headers_per_reply: 500,
            max_pending_headers_per_peer: 1_000,
            max_blocks_in_flight_per_peer: 16,
            // 128 full requests, half of what the service queues to a peer's control
            // connection.
            max_sync_txs_per_pass: 4_096,
            max_pending_blocks_per_peer: 64,
            max_held_bytes: HELD_MAX_BYTES,
            block_interval_secs: self.block_interval_secs,
            max_future_timestamp_secs: MAX_FUTURE_TIMESTAMP_SECS,
            pending_forget_intervals: 6,
            pool_limits: PoolLimits {
                max_txs: POOL_MAX_TXS,
                max_bytes: POOL_MAX_BYTES,
            },
            pool_tx_ttl_secs: POOL_TX_TTL_INTERVALS
                .saturating_mul(self.block_interval_secs)
                .max(POOL_TX_TTL_SECS),
            replace_bump_percent: REPLACE_BUMP_PERCENT,
            waiting_limits: WaitingLimits {
                max_txs: WAITING_MAX_TXS,
                ttl_secs: WAITING_TTL_INTERVALS.saturating_mul(self.block_interval_secs),
            },
            account_cache_size: ACCOUNT_CACHE_SIZE,
            ban_duration_secs: 3_600,
            request_timeout_secs: 5,
            inbound_tx_request_delay_millis: INBOUND_TX_REQUEST_DELAY_MILLIS,
            invalid_cache_size: 1_024,
            known_inventory_size: 4_096,
            producer,
            replace_proven_signatures: false,
        }
    }

    /// The producer settings of the producer rewarded at `reward_address`.
    pub const fn producer_config(reward_address: Address) -> ProducerConfig {
        ProducerConfig {
            reward_address,
            maturity_secs: MATURITY_SECS,
            rebuild_interval_secs: REBUILD_INTERVAL_SECS,
            candidate_refresh: CandidateRefreshSecs::DEFAULT,
            candidate_cap: CandidateCap::DEFAULT,
        }
    }
}

/// What every devnet sets for delayed actions: the bounds on an account's delays
/// ([`MIN_TRANSFER_DELAY_SECS`], [`MAX_TRANSFER_DELAY_SECS`],
/// [`MAX_OWNER_DELAY_SECS`] for the owner delay and the recovery delay, [`TIME_GRID_SECS`]),
/// [`ALERT_DELAYS_SECS`], `whitelist` as its watchtowers ([`ChainParams::watchtowers`] for a
/// devnet's own), the tip caps ([`MAX_CONFIG_CHANGE_TIP`], [`MAX_ALERT_TIP`]), and a release
/// limit of [`BLOCK_GAS_LIMIT`].
pub fn delay_params(whitelist: WatchtowerWhitelist) -> DelayParams {
    let alert_delays = AlertDelays::new(&ALERT_DELAYS_SECS)
        .expect("three steps, each of at least a second and longer than the one before");
    let delay_bounds = DelayBounds::new(
        MIN_TRANSFER_DELAY_SECS,
        MAX_TRANSFER_DELAY_SECS,
        MAX_OWNER_DELAY_SECS,
        MAX_OWNER_DELAY_SECS,
        TIME_GRID_SECS,
    )
    .expect("the devnet's bounds are in order, and its grid is within the shortest delay");
    DelayParams::new(
        delay_bounds,
        alert_delays,
        whitelist,
        TipCaps {
            max_config_change_tip: Amount(MAX_CONFIG_CHANGE_TIP),
            max_alert_tip: Amount(MAX_ALERT_TIP),
        },
        BLOCK_GAS_LIMIT,
    )
    .expect("a full block holds the heaviest delayed transfer")
}

/// The reward address of the producer numbered `producer_id`: the id in the last eight bytes,
/// big-endian, so that it reads off the hex.
pub fn reward_address(producer_id: u64) -> Address {
    let mut bytes = [0; 32];
    bytes[24..].copy_from_slice(&producer_id.to_be_bytes());
    Address::from(bytes)
}

/// What a stored chain of `config`'s network depends on, as one line: the genesis block (which
/// holds the network id and the starting target and base price), the signature scheme, the
/// accounts the genesis state funds, and `difficulty_adjustment`, the rule the targets of its
/// blocks follow, if it has one. A data directory is bound to it, so a later run with other
/// parameters is refused instead of continuing a chain it cannot extend.
/// The line also names `config.delay_params`, all of them (their encoding, which names every
/// field), which the rules of every block read: a node with others judges the same chain
/// differently.
pub fn network_params(
    config: &NodeConfig,
    difficulty_adjustment: Option<DifficultyAdjustment>,
) -> String {
    let mut accounts = Vec::new();
    for (address, balance) in &config.genesis_accounts {
        address.encode_to(&mut accounts);
        balance.encode_to(&mut accounts);
    }
    let mut params = format!(
        "genesis={} scheme={} genesis-accounts={} delay-params={}",
        config.genesis.hash(),
        config.signature_scheme.name(),
        ledger_hash(GENESIS_ACCOUNTS_TAG, &[&accounts]),
        ledger_hash(DELAY_PARAMS_TAG, &[&config.delay_params.encode()]),
    );
    // A chain of a fixed difficulty is bound as it was before there was an adjustment.
    if let Some(difficulty_adjustment) = difficulty_adjustment {
        params.push_str(&format!(
            " block-interval-secs={} difficulty-period-blocks={}",
            difficulty_adjustment.block_interval_secs, difficulty_adjustment.period_blocks,
        ));
    }
    params
}

#[cfg(test)]
#[path = "chain_params_test.rs"]
mod chain_params_test;
