use ledger_core::RecoveryDelay;

use super::*;
use starknet_pq_pow::compact_target::CompactTarget;
use starknet_pq_pow::work::Work;

fn params(network: u64, difficulty: u64) -> ChainParams {
    ChainParams {
        network: NetworkId(network),
        difficulty,
        schemes: SchemeSet::single(SignatureScheme::SlhBlake2s128s),
        // `FundedAccounts::new` derives a key for each, and the tests here read the first few.
        num_funded_accounts: 8,
        block_interval_secs: 10,
        difficulty_period_blocks: None,
    }
}

fn compact(bits: u32) -> CompactTarget {
    CompactTarget::from_bits(bits).expect("a canonical target in range")
}

#[test]
fn the_target_is_2_to_the_256_over_the_difficulty_rounded_down_to_compact() {
    // (2^256 - 1) / 2 is 2^255 - 1, and its compact form is the easiest target.
    assert_eq!(params(1, MIN_DIFFICULTY).target(), CompactTarget::EASIEST);
    assert_eq!(params(1, 3).target(), compact(0x2055_5555));
    assert_eq!(params(1, 10).target(), compact(0x2019_9999));
    assert_eq!(params(1, 1_000_000).target(), compact(0x1e10_c6f7));
    // The largest difficulty gives 2^192, far above the hardest target.
    assert_eq!(params(1, u64::MAX).target(), compact(0x1901_0000));
}

#[test]
fn a_block_at_the_target_takes_at_least_the_difficulty_in_hashes() {
    // Rounding down to the compact form makes the target harder, by less than one part in
    // 2^15.
    for difficulty in [2, 3, 10, 500, 1_000_000, 75_000_000, u64::MAX] {
        let work = params(1, difficulty).target().work();
        let asked = Work::from(u128::from(difficulty));
        let slack = Work::from(u128::from(difficulty >> 15) + 1);
        assert!(work >= asked, "difficulty {difficulty}: {work}");
        assert!(work <= asked.plus(slack), "difficulty {difficulty}: {work}");
    }
}

#[test]
#[should_panic(expected = "a difficulty is at least 2")]
fn a_difficulty_below_the_least_has_no_target() {
    params(1, MIN_DIFFICULTY - 1).target();
}

#[test]
fn genesis_differs_per_network_and_carries_the_target_and_no_transactions() {
    let genesis_7 = params(7, 10).genesis();
    let genesis_8 = params(8, 10).genesis();
    assert_ne!(genesis_7.hash(), genesis_8.hash());
    assert_eq!(genesis_7.difficulty_target, compact(0x2019_9999));
    assert_eq!(genesis_7.timestamp, GENESIS_TIMESTAMP);
    assert_eq!(genesis_7.base_price, BASE_PRICE);
    assert_eq!(genesis_7.tx_list_commitment, tx_list_root(&[]));
    assert_eq!(genesis_7.gas, GasAmount(0));
    assert_eq!(params(7, 10).genesis(), genesis_7);
}

#[test]
fn funded_accounts_are_distinct_reproducible_and_differ_per_network() {
    let accounts = FundedAccounts::new(&params(7, 10));
    assert_eq!(accounts.len(), 8);
    assert!(!accounts.is_empty());
    let genesis = accounts.genesis_accounts();
    let addresses: std::collections::HashSet<_> =
        genesis.iter().map(|(address, _)| *address).collect();
    assert_eq!(addresses.len(), genesis.len());
    assert!(
        genesis
            .iter()
            .all(|(_, balance)| *balance == FUNDED_BALANCE)
    );
    assert_eq!(genesis[3].0, accounts.address(3));
    assert_eq!(accounts.key(3).address(), accounts.address(3));
    assert_eq!(accounts.key(3).scheme(), SignatureScheme::SlhBlake2s128s);
    let wallet_accounts = accounts.wallet_accounts();
    assert_eq!(wallet_accounts.len(), accounts.len());
    assert_eq!(wallet_accounts[3].address(), accounts.address(3));
    assert_eq!(wallet_accounts[3].definition(), accounts.definition(3));
    // The same network gives the same accounts; another network, others.
    assert_eq!(
        FundedAccounts::new(&params(7, 99)).address(3),
        accounts.address(3)
    );
    assert_ne!(
        FundedAccounts::new(&params(8, 10)).address(3),
        accounts.address(3)
    );
}

const SLH_SHA2: SignatureScheme = SignatureScheme::SlhDsaSha2_128s;
const SLH_SHA2_128F: SignatureScheme = SignatureScheme::SlhDsaSha2_128f;
const SLH_BLAKE2S: SignatureScheme = SignatureScheme::SlhBlake2s128s;
const SLH_BLAKE2S_128F: SignatureScheme = SignatureScheme::SlhBlake2s128f;

/// Funded key hashes by network, scheme and account index.
const PINNED_FUNDED_ADDRESSES: &[(u64, SignatureScheme, u64, &str)] =
    include!("funded_addresses.in");

#[test]
fn funded_keys_have_the_pinned_addresses() {
    for &(network, scheme, index, address_hex) in PINNED_FUNDED_ADDRESSES {
        let params = params(network, 10);
        let key = SigningKey::from_seed(scheme, &params.funded_seed(scheme, index)).unwrap();
        let hex = key.address().to_string();
        assert_eq!(
            hex,
            address_hex,
            "network {network}, {}, account {index}",
            scheme.name()
        );
    }
}

#[test]
fn the_pinned_addresses_are_the_ones_the_genesis_state_funds() {
    // `FundedAccounts` derives every key up to the last index, so this takes the pinned
    // accounts with the lowest indexes: one of each kind, 0 and 2 alone, 1 with the short delay
    // and 3 with the long one.
    let accounts = FundedAccounts::new(&ChainParams {
        schemes: SchemeSet::single(SLH_BLAKE2S),
        num_funded_accounts: 4,
        ..params(1, 10)
    });
    let funded: Vec<(String, u128)> = accounts
        .genesis_accounts()
        .into_iter()
        .map(|(address, balance)| (address.to_string(), balance))
        .collect();
    let pinned: Vec<(String, u128)> = PINNED_FUNDED_ADDRESSES
        .iter()
        .filter(|&&(network, scheme, index, _)| network == 1 && scheme == SLH_BLAKE2S && index < 4)
        .map(|&(_, _, _, address_hex)| (address_hex.to_owned(), FUNDED_BALANCE))
        .collect();
    assert_eq!(funded, pinned);
}

#[test]
fn funded_accounts_start_at_their_key_hash_and_odd_accounts_install_a_policy() {
    let accounts = FundedAccounts::new(&params(7, 10));
    // An account of even index: its key signs alone, at once, with no watchtowers or
    // guardian.
    assert_eq!(
        accounts.definition(4),
        &AccountDefinition::initial(accounts.address(4))
    );
    let definition = accounts.definition(4);
    assert_eq!(
        definition.key_hashes(),
        [accounts.key(4).public_key().key_hash()]
    );
    assert_eq!(definition.threshold(), 1);
    assert_eq!(definition.transfer_delay_seconds(), 0);
    assert!(definition.watchtowers().is_empty());
    assert_eq!(definition.guardian(), None);
    // One of odd index: its key signs alone, its transfers and its owner's changes wait the
    // shortest delay, 3 minutes, or ten block intervals at index 3 modulo 4, 100 seconds held
    // at that shortest delay, account 0 is its guardian, and its guardian alone changes
    // nothing, but for account 5, which it may recover after 3 minutes.
    for (index, delay_secs, recovery_delay) in [
        (1, 180, RecoveryDelay::Never),
        (3, 180, RecoveryDelay::Never),
        (5, 180, RecoveryDelay::After(180)),
        (7, 180, RecoveryDelay::Never),
    ] {
        let definition = accounts.definition(index);
        assert_eq!(
            definition.key_hashes(),
            [accounts.key(index).public_key().key_hash()]
        );
        assert_eq!(definition.threshold(), 1);
        assert_eq!(definition.transfer_delay_seconds(), delay_secs);
        assert_eq!(definition.owner_delay_seconds(), delay_secs);
        assert_eq!(definition.recovery_delay(), recovery_delay);
        assert!(definition.watchtowers().is_empty());
        assert_eq!(definition.guardian(), Some(accounts.address(0)));
        assert!(accounts.wallet_accounts()[index].transfers_wait());
    }
    assert!(!accounts.wallet_accounts()[4].transfers_wait());
    // Account 0, the guardian, has none of its own.
    assert_eq!(accounts.definition(0).guardian(), None);
    assert_eq!(accounts.genesis_accounts()[3].0, accounts.address(3));
    assert_eq!(
        accounts.address(3).as_bytes(),
        accounts.key(3).public_key().key_hash().0.as_bytes()
    );
}

#[test]
fn test_account_5_alone_has_recovery_on_with_a_recovery_key_anyone_can_derive() {
    let params = params(7, 10);
    let accounts = FundedAccounts::new(&params);
    // Of the 8 accounts, account 5 alone: its guardian may recover it after its owner delay,
    // 3 minutes, which the network's bounds accept. A second shorter is below its owner delay.
    let with_recovery: Vec<usize> = (0..accounts.len())
        .filter(|&index| accounts.definition(index).recovery_delay() != RecoveryDelay::Never)
        .collect();
    assert_eq!(with_recovery, [5]);
    let definition = accounts.definition(5);
    assert_eq!(definition.recovery_delay(), RecoveryDelay::After(180));
    assert_eq!(definition.owner_delay_seconds(), 180);
    assert_eq!(definition.guardian(), Some(accounts.address(0)));
    assert_eq!(
        params
            .delay_params()
            .delay_bounds()
            .check_definition(definition),
        Ok(())
    );
    assert_eq!(
        AccountDelays::new(180, 180, RecoveryDelay::After(179)),
        Err(
            ledger_core::AccountDelaysError::RecoveryDelayBelowOwnerDelay {
                owner_delay_seconds: 180,
                recovery_delay_seconds: 179,
            }
        )
    );
    // Its recovery key's seed: the first 48 bytes of the blocks
    // H("SNPQ/DEVNET-RECOVERY-KEY/v0", network id, index, counter) for counters 0 and 1.
    let block = |counter: u64| {
        ledger_hash(
            DomainTag::new("SNPQ/DEVNET-RECOVERY-KEY/v0"),
            &[
                &7u64.to_be_bytes(),
                &5u64.to_be_bytes(),
                &counter.to_be_bytes(),
            ],
        )
    };
    let seed = [block(0).as_bytes().as_slice(), &block(1).as_bytes()[..16]].concat();
    assert_eq!(seed.len(), SignatureScheme::SlhBlake2s128s.seed_bytes());
    let recovery_key = SigningKey::from_seed(SignatureScheme::SlhBlake2s128s, &seed).unwrap();
    // Account 5 alone has one, and the wallet holds it for account 5 alone.
    let wallet_accounts = accounts.wallet_accounts();
    assert_eq!(wallet_accounts.len(), accounts.len());
    for (index, wallet_account) in wallet_accounts.iter().enumerate() {
        let expected = (index == 5).then(|| recovery_key.public_key());
        assert_eq!(
            accounts.recovery_key(index).map(SigningKey::public_key),
            expected
        );
        assert_eq!(
            wallet_account.recovery_key().map(SigningKey::public_key),
            expected
        );
    }
    // A devnet of 5 accounts funds no account 5, so none of its accounts has a recovery key.
    let few = FundedAccounts::new(&ChainParams {
        num_funded_accounts: 5,
        ..params
    });
    assert_eq!(
        (0..few.len())
            .filter(|&index| few.recovery_key(index).is_some())
            .count(),
        0
    );
    assert_eq!(
        few.wallet_accounts()
            .iter()
            .filter(|account| account.recovery_key().is_some())
            .count(),
        0
    );
}

#[test]
fn seeds_have_the_length_of_every_scheme() {
    for scheme in SignatureScheme::ALL {
        let params = ChainParams {
            num_funded_accounts: 32,
            block_interval_secs: 10,
            difficulty_period_blocks: None,
            ..params(7, 10)
        };
        assert_eq!(params.funded_seed(scheme, 0).len(), scheme.seed_bytes());
        assert_ne!(params.funded_seed(scheme, 0), params.funded_seed(scheme, 1));
    }
}

#[test]
fn node_config_validates_for_a_relay_node_and_a_producer() {
    let accounts = FundedAccounts::new(&params(7, 10));
    let relay = params(7, 10).node_config(accounts.genesis_accounts(), true, None);
    assert_eq!(relay.validate(), Ok(()));
    assert_eq!(relay.producer, None);
    assert!(relay.relay_txs);
    let tx_simulator = params(7, 10).node_config(accounts.genesis_accounts(), false, None);
    assert_eq!(tx_simulator.validate(), Ok(()));
    assert!(!tx_simulator.relay_txs);
    assert_eq!(relay.genesis, params(7, 10).genesis());
    assert_eq!(relay.genesis_accounts, accounts.genesis_accounts());
    assert_eq!(
        relay.signature_schemes,
        SchemeSet::single(SignatureScheme::SlhBlake2s128s)
    );
    assert_eq!(relay.block_gas_limit, BLOCK_GAS_LIMIT);

    let producer = ChainParams::producer_config(reward_address(3));
    let producing = params(7, 10).node_config(accounts.genesis_accounts(), true, Some(producer));
    assert_eq!(producing.validate(), Ok(()));
    assert_eq!(producing.producer, Some(producer));
    assert_eq!(producer.reward_address, reward_address(3));
    assert_eq!(producer.rebuild_interval_secs, REBUILD_INTERVAL_SECS);
    assert_eq!(producer.candidate_refresh.get(), 60);
    assert_eq!(producer.candidate_cap.get(), 1_000);
}

#[test]
fn reward_address_puts_the_id_in_the_last_bytes() {
    let mut expected = [0; 32];
    expected[31] = 3;
    assert_eq!(reward_address(3), Address::from(expected));
    assert_eq!(
        reward_address(0x0102_0304_0506_0708).to_string(),
        "0000000000000000000000000000000000000000000000000102030405060708"
    );
}

#[test]
fn the_number_of_funded_accounts_is_the_network_s_and_keeps_each_account() {
    let with_accounts = |num_funded_accounts: u64| {
        FundedAccounts::new(&ChainParams {
            num_funded_accounts,
            ..params(7, 10)
        })
    };
    let few = with_accounts(2);
    let default = with_accounts(32);
    // The keys are derived on every core, each thread taking every n-th account. 67 is more
    // than the cores of a development machine or a CI runner, so every thread derives several,
    // and it is prime, so it is a multiple of no smaller number of threads and the threads
    // derive unequal shares. Each key costs hundreds of thousands of hashes, so no more.
    let many = with_accounts(67);
    assert_eq!((few.len(), default.len(), many.len()), (2, 32, 67));
    // Account `index` is the same account in each, in the same place.
    for index in 0..2 {
        assert_eq!(few.address(index), many.address(index));
    }
    for index in 0..32 {
        assert_eq!(default.address(index), many.address(index));
    }
    let addresses: std::collections::HashSet<_> =
        (0..67).map(|index| many.address(index)).collect();
    assert_eq!(addresses.len(), 67);
    // Each uses the key of its own seed, whichever thread derived it.
    let params = ChainParams {
        num_funded_accounts: 67,
        ..params(7, 10)
    };
    for index in [0, 1, 33, 65, 66] {
        let scheme = params.schemes.first();
        let key = SigningKey::from_seed(scheme, &params.funded_seed(scheme, index)).unwrap();
        assert_eq!(
            *many.definition(index as usize),
            funded_definition(
                index,
                key.public_key().key_hash(),
                params.long_delay_secs(),
                || many.address(0)
            )
        );
        assert_eq!(many.key(index as usize).public_key(), key.public_key());
    }
}

#[test]
fn the_timeouts_are_multiples_of_the_block_interval() {
    let accounts = FundedAccounts::new(&params(7, 10));
    let minute_blocks = ChainParams {
        block_interval_secs: 60,
        ..params(7, 10)
    };
    let config = minute_blocks.node_config(accounts.genesis_accounts(), true, None);
    assert_eq!(config.validate(), Ok(()));
    assert_eq!(config.block_interval_secs, 60);
    assert_eq!(config.waiting_limits.ttl_secs, 180);
    assert_eq!(config.pending_forget_intervals, 6);
    let default = params(7, 10).node_config(accounts.genesis_accounts(), true, None);
    assert_eq!(default.block_interval_secs, 10);
    assert_eq!(default.waiting_limits.ttl_secs, 30);
}

#[test]
fn a_stored_chain_is_bound_to_its_difficulty_adjustment() {
    let accounts = FundedAccounts::new(&params(7, 10));
    let config = params(7, 10).node_config(accounts.genesis_accounts(), true, None);
    let fixed = network_params(&config, None);
    // A chain of a fixed difficulty is bound as before there was an adjustment.
    assert!(fixed.starts_with(&format!(
        "genesis={} scheme=SLH-BLAKE2s-128s genesis-accounts=",
        config.genesis.hash()
    )));
    assert!(!fixed.contains("difficulty-period-blocks"));
    let adjustment = |block_interval_secs, period_blocks| {
        Some(DifficultyAdjustment {
            block_interval_secs,
            period_blocks,
        })
    };
    let minute = network_params(&config, adjustment(60, 60));
    assert_eq!(
        minute,
        format!("{fixed} block-interval-secs=60 difficulty-period-blocks=60")
    );
    // Another interval or another period is another network.
    assert_ne!(network_params(&config, adjustment(180, 60)), minute);
    assert_ne!(network_params(&config, adjustment(60, 30)), minute);
    // So is another number of funded accounts.
    let more_accounts = FundedAccounts::new(&ChainParams {
        num_funded_accounts: 9,
        ..params(7, 10)
    });
    let more = params(7, 10).node_config(more_accounts.genesis_accounts(), true, None);
    assert_ne!(network_params(&more, None), fixed);
}

#[test]
fn a_stored_chain_of_several_schemes_is_bound_to_all_of_them() {
    let two_schemes = ChainParams {
        schemes: SchemeSet::new(&[SLH_BLAKE2S, SLH_SHA2]).unwrap(),
        ..params(7, 10)
    };
    let accounts = FundedAccounts::new(&two_schemes);
    let config = two_schemes.node_config(accounts.genesis_accounts(), true, None);
    assert!(network_params(&config, None).starts_with(&format!(
        "genesis={} scheme=SLH-DSA-SHA2-128s,SLH-BLAKE2s-128s genesis-accounts=",
        config.genesis.hash()
    )));
}

#[test]
fn the_schemes_take_the_funded_accounts_in_turn() {
    let two_schemes = ChainParams {
        schemes: SchemeSet::new(&[SLH_BLAKE2S, SLH_SHA2]).unwrap(),
        num_funded_accounts: 5,
        ..params(1, 10)
    };
    let expected = [
        (SLH_SHA2, 0),
        (SLH_BLAKE2S, 0),
        (SLH_SHA2, 1),
        (SLH_BLAKE2S, 1),
        (SLH_SHA2, 2),
    ];
    assert_eq!(
        (0..5)
            .map(|position| two_schemes.funded_account(position))
            .collect::<Vec<_>>(),
        expected
    );
    // An account of a scheme and an index has the key a network of that scheme alone gives
    // it: the addresses the demo wallet pins.
    let accounts = FundedAccounts::new(&two_schemes);
    let pinned = |scheme, index| {
        PINNED_FUNDED_ADDRESSES
            .iter()
            .find(|&&(network, pinned_scheme, pinned_index, _)| {
                network == 1 && pinned_scheme == scheme && pinned_index == index
            })
            .map(|&(_, _, _, address_hex)| address_hex)
            .unwrap()
    };
    for (position, (scheme, index)) in expected.into_iter().enumerate() {
        assert_eq!(accounts.key(position).scheme(), scheme);
        assert_eq!(
            accounts.address(position).to_string(),
            pinned(scheme, index)
        );
        // The policy follows the account's place in the funded range, not its scheme's index.
        assert_eq!(
            *accounts.definition(position),
            funded_definition(
                position as u64,
                accounts.key(position).public_key().key_hash(),
                two_schemes.long_delay_secs(),
                || accounts.address(0)
            )
        );
    }
    // A network of one scheme has account `position` at index `position`.
    let one_scheme = params(1, 10);
    for position in 0..5 {
        assert_eq!(one_scheme.funded_account(position), (SLH_BLAKE2S, position));
    }
}

#[test]
fn the_rules_are_the_network_s_target_adjustment_base_price_and_reward() {
    let fixed = params(7, 10);
    assert_eq!(fixed.difficulty_adjustment(), None);
    assert_eq!(
        fixed.rules(),
        DevnetRules {
            chain_id: ChainId(0x5350),
            start_target: compact(0x2019_9999),
            difficulty_adjustment: None,
            base_price: BasePriceRule::constant(NonZeroU64::new(BASE_PRICE).unwrap()),
            reward: BLOCK_REWARD,
        }
    );
    let adjusted = ChainParams {
        block_interval_secs: 60,
        difficulty_period_blocks: Some(DIFFICULTY_PERIOD_BLOCKS),
        ..fixed
    };
    let adjustment = DifficultyAdjustment {
        block_interval_secs: 60,
        period_blocks: 60,
    };
    assert_eq!(adjusted.difficulty_adjustment(), Some(adjustment));
    assert_eq!(
        adjusted.rules(),
        DevnetRules {
            difficulty_adjustment: Some(adjustment),
            ..fixed.rules()
        }
    );
}

#[test]
fn a_transaction_stays_in_the_pool_an_hour_or_sixty_intervals() {
    let accounts = FundedAccounts::new(&params(7, 10));
    let pool_ttl = |block_interval_secs: u64| {
        ChainParams {
            block_interval_secs,
            ..params(7, 10)
        }
        .node_config(accounts.genesis_accounts(), true, None)
        .pool_tx_ttl_secs
    };
    assert_eq!(pool_ttl(10), 3_600);
    assert_eq!(pool_ttl(60), 3_600);
    assert_eq!(pool_ttl(61), 3_660);
    assert_eq!(pool_ttl(600), 36_000);
    assert_eq!(pool_ttl(86_400), 5_184_000);
}

#[test]
fn the_watchtowers_are_up_to_three_even_accounts_below_the_last_even_one() {
    let indexes = |num_funded_accounts: u64| {
        ChainParams {
            num_funded_accounts,
            ..params(7, 10)
        }
        .watchtower_indexes()
    };
    // dev-01's 512 leaves 510 to the demo wallet's faucet; a local devnet's 256 leaves 254.
    assert_eq!(indexes(512), [508, 506, 504]);
    assert_eq!(indexes(511), [508, 506, 504]);
    assert_eq!(indexes(256), [252, 250, 248]);
    // A small devnet has as many as fit above account 0, the guardian of the odd ones.
    assert_eq!(indexes(8), [4, 2]);
    assert_eq!(indexes(5), [2]);
    assert!(indexes(4).is_empty());
    assert!(indexes(MIN_FUNDED_ACCOUNTS).is_empty());
}

#[test]
fn the_watchtowers_are_the_funded_accounts_at_their_indexes() {
    let params = params(7, 10);
    let accounts = FundedAccounts::new(&params);
    assert_eq!(
        params.watchtowers(),
        [accounts.address(4), accounts.address(2)]
    );
    // Each signs alone: its alerts need no guardian's signature.
    for index in params.watchtower_indexes() {
        let index = usize::try_from(index).unwrap();
        assert_eq!(accounts.definition(index).guardian(), None);
    }
    let mut sorted = params.watchtowers();
    sorted.sort();
    assert_eq!(
        params.delay_params().watchtower_whitelist().addresses(),
        sorted.as_slice()
    );
}

#[test]
fn every_node_of_a_devnet_has_the_devnet_s_delay_parameters() {
    let delay_params = params(7, 10).delay_params();
    let delay_bounds = delay_params.delay_bounds();
    assert_eq!(delay_bounds.min_transfer_delay_seconds(), 180);
    assert_eq!(delay_bounds.max_transfer_delay_seconds(), 172_800);
    assert_eq!(delay_bounds.max_owner_delay_seconds(), 31_536_000);
    assert_eq!(delay_bounds.max_recovery_delay_seconds(), 31_536_000);
    assert_eq!(delay_bounds.time_grid().seconds(), 60);
    assert_eq!(delay_params.alert_delays().steps(), [300, 600, 1_200]);
    // Every step lengthens the wait of an account with the shortest delay, and is a whole
    // number of grid cells.
    for step in ALERT_DELAYS_SECS {
        assert!(step > MIN_TRANSFER_DELAY_SECS, "{step} s");
        assert_eq!(step % TIME_GRID_SECS, 0, "{step} s");
    }
    let accounts = FundedAccounts::new(&params(7, 10));
    for relay_txs in [true, false] {
        let config = params(7, 10).node_config(accounts.genesis_accounts(), relay_txs, None);
        assert_eq!(config.delay_params, delay_params);
    }
}

#[test]
fn test_the_accounts_with_a_guardian_wait_the_network_s_shortest_transfer_delay() {
    // At 10-second blocks the long delay, 100 seconds, is held at the shortest, 3 minutes.
    let params = params(7, 10);
    let accounts = FundedAccounts::new(&params);
    let bounds = *params.delay_params().delay_bounds();
    for index in 0..accounts.len() {
        let definition = accounts.definition(index);
        let expected = if index % 2 == 1 { 180 } else { 0 };
        assert_eq!(
            definition.transfer_delay_seconds(),
            expected,
            "account {index}"
        );
        assert_eq!(
            bounds.check_definition(definition),
            Ok(()),
            "account {index}"
        );
    }
    assert_eq!(
        accounts.definition(5).recovery_delay(),
        RecoveryDelay::After(180)
    );
}

#[test]
fn test_a_stored_chain_is_bound_to_each_delay_parameter() {
    let accounts = FundedAccounts::new(&params(7, 10));
    let config = params(7, 10).node_config(accounts.genesis_accounts(), true, None);
    let line = network_params(&config, None);
    // The devnet's own values, written out: 3 minutes to 2 days, a year, a grid of a minute,
    // steps of 5, 10 and 20 minutes, tips of at most 1,000 and a release limit of a full block.
    let build = |bounds: [u64; 5],
                 steps: &[u64],
                 watchtowers: &[Address],
                 tips: [u128; 2],
                 block_release_gas_limit: GasAmount| {
        let [min_transfer, max_transfer, max_owner, max_recovery, grid] = bounds;
        DelayParams::new(
            DelayBounds::new(min_transfer, max_transfer, max_owner, max_recovery, grid)
                .expect("the bounds are in order, and the grid is within the shortest delay"),
            AlertDelays::new(steps).expect("steps in increasing order"),
            WatchtowerWhitelist::new(watchtowers).expect("sorted and distinct"),
            TipCaps {
                max_config_change_tip: GasPrice(tips[0]),
                max_alert_tip: GasPrice(tips[1]),
            },
            block_release_gas_limit,
        )
        .expect("a full block covers the heaviest delayed transfer")
    };
    let bounds = [180, 172_800, 31_536_000, 31_536_000, 60];
    let steps = [300, 600, 1_200];
    let mut watchtowers = params(7, 10).watchtowers();
    watchtowers.sort();
    let tips = [1_000, 1_000];
    let line_of = |delay_params: DelayParams| {
        network_params(
            &NodeConfig {
                delay_params,
                ..config.clone()
            },
            None,
        )
    };
    // The same values give the same line.
    assert_eq!(
        build(bounds, &steps, &watchtowers, tips, BLOCK_GAS_LIMIT),
        config.delay_params
    );
    assert_eq!(
        line_of(build(bounds, &steps, &watchtowers, tips, BLOCK_GAS_LIMIT)),
        line
    );
    // Any one value that differs gives another line: a run with it is refused on the data
    // directory of this one.
    let others = [
        (
            "the shortest transfer delay",
            build(
                [181, 172_800, 31_536_000, 31_536_000, 60],
                &steps,
                &watchtowers,
                tips,
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the longest transfer delay",
            build(
                [180, 172_801, 31_536_000, 31_536_000, 60],
                &steps,
                &watchtowers,
                tips,
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the longest owner delay",
            build(
                [180, 172_800, 31_535_999, 31_536_000, 60],
                &steps,
                &watchtowers,
                tips,
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            // The devnet's is the highest a network may set, so it is lowered with the owner's:
            // this differs from the entry above in the recovery delay alone.
            "the longest recovery delay",
            build(
                [180, 172_800, 31_535_999, 31_535_999, 60],
                &steps,
                &watchtowers,
                tips,
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the time grid",
            build(
                [180, 172_800, 31_536_000, 31_536_000, 61],
                &steps,
                &watchtowers,
                tips,
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the first alert step",
            build(
                bounds,
                &[301, 600, 1_200],
                &watchtowers,
                tips,
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the second alert step",
            build(
                bounds,
                &[300, 601, 1_200],
                &watchtowers,
                tips,
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the third alert step",
            build(
                bounds,
                &[300, 600, 1_201],
                &watchtowers,
                tips,
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the number of alert steps",
            build(bounds, &[300, 600], &watchtowers, tips, BLOCK_GAS_LIMIT),
        ),
        (
            "a watchtower",
            build(bounds, &steps, &watchtowers[1..], tips, BLOCK_GAS_LIMIT),
        ),
        (
            "the tip cap of a config change",
            build(
                bounds,
                &steps,
                &watchtowers,
                [1_001, 1_000],
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the tip cap of an alert",
            build(
                bounds,
                &steps,
                &watchtowers,
                [1_000, 1_001],
                BLOCK_GAS_LIMIT,
            ),
        ),
        (
            "the release gas limit",
            build(
                bounds,
                &steps,
                &watchtowers,
                tips,
                GasAmount(BLOCK_GAS_LIMIT.0 - 1),
            ),
        ),
    ];
    let mut lines = vec![line];
    for (name, other) in others {
        let other_line = line_of(other);
        assert!(!lines.contains(&other_line), "{name}");
        lines.push(other_line);
    }
}

#[test]
fn test_a_long_delay_is_ten_block_intervals_within_the_transfer_delays() {
    let long_delay_secs = |block_interval_secs| {
        ChainParams {
            block_interval_secs,
            ..params(7, 10)
        }
        .long_delay_secs()
    };
    // Ten intervals of up to 18 seconds are at most the shortest delay of 3 minutes, which
    // holds the long delay there.
    assert_eq!(long_delay_secs(1), 180);
    assert_eq!(long_delay_secs(10), 180);
    assert_eq!(long_delay_secs(18), 180);
    assert_eq!(long_delay_secs(19), 190);
    assert_eq!(long_delay_secs(60), 600);
    // The longest interval whose ten fit the longest transfer delay of 2 days, and the first
    // past it.
    assert_eq!(long_delay_secs(17_280), 172_800);
    assert_eq!(long_delay_secs(17_281), 172_800);
    assert_eq!(long_delay_secs(MAX_BLOCK_INTERVAL_SECS), 172_800);
    // Only the accounts of index 3 modulo 4 have it.
    let with_long_delay: Vec<u64> = (0..12).filter(|index| has_long_delay(*index)).collect();
    assert_eq!(with_long_delay, [3, 7, 11]);
}
