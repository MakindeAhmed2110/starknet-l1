use super::*;
use starknet_pq_api::aux_calls::TargetName;

use crate::mining_rpc_config::MiningRpcConfig;

/// Parses `args` as the command line of the process its first word names: `tx-simulator`
/// stands for the `spq-tx-simulator` binary, whose flags follow it, and any other word is
/// `spq-devnet`'s command.
fn parse(args: &[&str]) -> Result<Command, CliError> {
    match args.split_first() {
        Some((&"tx-simulator", flags)) => parse_tx_simulator_args(flags.iter().map(OsString::from)),
        _ => parse_args(args.iter().map(OsString::from)),
    }
}

fn addr(text: &str) -> SocketAddr {
    text.parse().unwrap()
}

#[test]
fn run_without_flags_is_the_default_relay_node() {
    assert_eq!(
        parse(&["run"]),
        Ok(Command::Run(Box::new(default_config())))
    );
    let config = default_config();
    assert_eq!(config.listen, addr("127.0.0.1:0"));
    assert_eq!(config.producer_id, None);
    assert_eq!(config.params.difficulty, DEFAULT_DIFFICULTY);
    assert_eq!(config.params.min_price.get(), GasPrice(1));
    assert_eq!(config.params.network, DEFAULT_NETWORK);
    assert_eq!(
        config.params.schemes,
        SchemeSet::single(SignatureScheme::SlhBlake2s128s)
    );
    assert_eq!(config.params.block_interval_secs, 10);
    // The difficulty is adjusted unless the command line says otherwise.
    assert_eq!(config.params.difficulty_period_blocks, Some(60));
    assert_eq!(config.payment_interval, None);
    assert_eq!(config.run_for, None);
    assert_eq!(config.metrics_listen, None);
    assert!(!config.verbose);
    // A node verifies proofs of the standard format unless told otherwise, and keeps the
    // signatures they cover and its last five checkpoints.
    assert_eq!(config.proof_format, Some(ProofFormat::Standard));
    assert!(!config.replace_proven_signatures);
    assert_eq!(config.checkpoint_cap.map(CheckpointCap::get), Some(5));
}

#[test]
fn a_node_takes_another_proof_format_or_none() {
    let proof_format = |args: &[&str]| match parse(args) {
        Ok(Command::Run(config)) => config.proof_format,
        other => panic!("a config, got {other:?}"),
    };
    for process in ["run", "tx-simulator"] {
        assert_eq!(proof_format(&[process]), Some(ProofFormat::Standard));
        assert_eq!(
            proof_format(&[process, "--insecure-test-proofs"]),
            Some(ProofFormat::InsecureTest)
        );
        assert_eq!(proof_format(&[process, "--no-proofs"]), None);
    }
}

#[test]
fn a_node_with_a_verifier_may_replace_the_signatures_its_proofs_cover() {
    let replaces = |args: &[&str]| match parse(args) {
        Ok(Command::Run(config)) => config.replace_proven_signatures,
        other => panic!("a config, got {other:?}"),
    };
    for process in ["run", "tx-simulator"] {
        assert!(!replaces(&[process]));
        assert!(replaces(&[process, "--replace-signatures"]));
        assert!(replaces(&[
            process,
            "--insecure-test-proofs",
            "--replace-signatures"
        ]));
        // With no verifier there is no proof to replace a signature by, in either order.
        for args in [
            [process, "--replace-signatures", "--no-proofs"],
            [process, "--no-proofs", "--replace-signatures"],
        ] {
            assert_eq!(parse(&args), Err(CliError::ReplaceSignaturesWithoutProofs));
        }
    }
}

#[test]
fn a_node_with_a_verifier_keeps_its_last_five_checkpoints_or_as_many_as_it_is_told() {
    let cap = |args: &[&str]| match parse(args) {
        Ok(Command::Run(config)) => config.checkpoint_cap.map(CheckpointCap::get),
        other => panic!("a config, got {other:?}"),
    };
    for process in ["run", "tx-simulator"] {
        assert_eq!(cap(&[process]), Some(5));
        assert_eq!(cap(&[process, "--keep-checkpoints", "7"]), Some(7));
        assert_eq!(cap(&[process, "--keep-checkpoints", "all"]), None);
        // The smallest and the largest cap are taken, and the first number past each is not.
        assert_eq!(cap(&[process, "--keep-checkpoints", "2"]), Some(2));
        assert_eq!(
            cap(&[process, "--keep-checkpoints", "1000000"]),
            Some(1_000_000)
        );
        for outside in ["1", "1000001"] {
            assert_eq!(
                parse(&[process, "--keep-checkpoints", outside]),
                Err(CliError::OutOfRange {
                    flag: "--keep-checkpoints".to_string(),
                    min: 2,
                    max: 1_000_000,
                    value: outside.to_string(),
                })
            );
        }
        assert_eq!(
            parse(&[process, "--keep-checkpoints"]),
            Err(CliError::MissingValue {
                flag: "--keep-checkpoints".to_string(),
            })
        );
        // With no verifier the node makes no checkpoint to keep or drop: it has no cap, and
        // is told of none, in either order.
        assert_eq!(cap(&[process, "--no-proofs"]), None);
        for args in [
            [process, "--keep-checkpoints", "7", "--no-proofs"],
            [process, "--no-proofs", "--keep-checkpoints", "7"],
            [process, "--no-proofs", "--keep-checkpoints", "all"],
        ] {
            assert_eq!(parse(&args), Err(CliError::KeepCheckpointsWithoutProofs));
        }
    }
    assert_eq!(
        CliError::KeepCheckpointsWithoutProofs.to_string(),
        "`--keep-checkpoints` needs a proof verifier, and `--no-proofs` gives none"
    );
}

#[test]
fn every_flag_applies() {
    let parsed = parse(&[
        "run",
        "--listen",
        "127.0.0.1:9000",
        "--peer",
        "127.0.0.1:9001",
        "--peer",
        "[::1]:9002",
        "--producer",
        "3",
        "--difficulty",
        "1000",
        "--min-price",
        "7",
        "--scheme",
        "slh-dsa-sha2-128s",
        "--network",
        "42",
        "--status-secs",
        "2",
        "--run-secs",
        "60",
        "--data-dir",
        "/var/lib/spq/producer-3",
        "--metrics-listen",
        "0.0.0.0:9100",
        "--api-listen",
        "127.0.0.1:9545",
        "--block-interval-secs",
        "60",
        "--fixed-difficulty",
        "--verbose",
        "--insecure-test-proofs",
        "--replace-signatures",
        "--keep-checkpoints",
        "7",
    ]);
    assert_eq!(
        parsed,
        Ok(Command::Run(Box::new(DevnetConfig {
            listen: addr("127.0.0.1:9000"),
            peers: vec![addr("127.0.0.1:9001"), addr("[::1]:9002")],
            peer_names: vec![],
            params: ChainParams {
                network: NetworkId(42),
                difficulty: 1000,
                min_price: NonZeroGasPrice::new(GasPrice(7)).unwrap(),
                schemes: SchemeSet::single(SignatureScheme::SlhDsaSha2_128s),
                block_interval_secs: 60,
                difficulty_period_blocks: None,
            },
            relay_txs: true,
            producer_id: Some(3),
            payment_interval: None,
            split_accounts: false,
            seed: DEFAULT_SEED,
            data_dir: Some("/var/lib/spq/producer-3".into()),
            metrics_listen: Some(addr("0.0.0.0:9100")),
            api_listen: Some(addr("127.0.0.1:9545")),
            mining_rpc: None,
            simulator: SimulatorConfig::default(),
            status_interval: Duration::from_secs(2),
            run_for: Some(Duration::from_secs(60)),
            verbose: true,
            proof_format: Some(ProofFormat::InsecureTest),
            replace_proven_signatures: true,
            checkpoint_cap: Some(CheckpointCap::new(7).unwrap()),
        })))
    );
}

#[test]
fn help_wins_anywhere() {
    assert_eq!(parse(&["help"]), Ok(Command::Help));
    assert_eq!(parse(&["--help"]), Ok(Command::Help));
    assert_eq!(parse(&["-h"]), Ok(Command::Help));
    assert_eq!(
        parse(&["run", "--producer", "1", "--help"]),
        Ok(Command::Help)
    );
}

#[test]
fn run_secs_zero_means_until_interrupted() {
    let Ok(Command::Run(config)) = parse(&["run", "--run-secs", "0"]) else {
        panic!("not a run");
    };
    assert_eq!(config.run_for, None);
}

#[test]
fn missing_unknown_and_valueless_arguments_are_rejected() {
    assert_eq!(parse(&[]), Err(CliError::MissingCommand));
    assert_eq!(
        parse(&["mine"]),
        Err(CliError::UnknownCommand("mine".to_string()))
    );
    assert_eq!(
        parse(&["run", "--port", "9000"]),
        Err(CliError::UnknownFlag("--port".to_string()))
    );
    assert_eq!(
        parse(&["run", "--peer"]),
        Err(CliError::MissingValue {
            flag: "--peer".to_string()
        })
    );
    assert_eq!(
        parse(&["run", "--producer", "1", "extra"]),
        Err(CliError::UnknownFlag("extra".to_string()))
    );
}

#[test]
fn numbers_are_checked_for_shape_and_range() {
    assert_eq!(
        parse(&["run", "--producer", "0"]),
        Err(CliError::OutOfRange {
            flag: "--producer".to_string(),
            min: 1,
            max: u64::MAX,
            value: "0".to_string(),
        })
    );
    assert_eq!(
        parse(&["run", "--difficulty", "many"]),
        Err(CliError::NotAWholeNumber {
            flag: "--difficulty".to_string(),
            value: "many".to_string(),
        })
    );
    assert_eq!(
        parse(&["run", "--difficulty", "99999999999999999999999"]),
        Err(CliError::OutOfRange {
            flag: "--difficulty".to_string(),
            min: 2,
            max: u64::MAX,
            value: "99999999999999999999999".to_string(),
        })
    );
    assert_eq!(
        parse(&["run", "--min-price", "0"]),
        Err(CliError::OutOfRange {
            flag: "--min-price".to_string(),
            min: 1,
            max: u64::MAX,
            value: "0".to_string(),
        })
    );
    // A difficulty of 2 is the easiest target a header may hold; below it there is none.
    for below in ["0", "1"] {
        assert_eq!(
            parse(&["run", "--difficulty", below]),
            Err(CliError::OutOfRange {
                flag: "--difficulty".to_string(),
                min: 2,
                max: u64::MAX,
                value: below.to_string(),
            })
        );
    }
    for (within, difficulty) in [("2", 2), ("18446744073709551615", u64::MAX)] {
        let Ok(Command::Run(config)) = parse(&["run", "--difficulty", within]) else {
            panic!("a difficulty of {within} is in range");
        };
        assert_eq!(config.params.difficulty, difficulty);
        config.params.target();
    }
    assert_eq!(
        parse(&["tx-simulator", "--txs-per-block", "1025"]),
        Err(CliError::OutOfRange {
            flag: "--txs-per-block".to_string(),
            min: 1,
            max: 1_024,
            value: "1025".to_string(),
        })
    );
    for out_of_range in ["0", "86401"] {
        assert_eq!(
            parse(&["tx-simulator", "--block-interval-secs", out_of_range]),
            Err(CliError::OutOfRange {
                flag: "--block-interval-secs".to_string(),
                min: 1,
                max: 86_400,
                value: out_of_range.to_string(),
            })
        );
    }
    assert_eq!(
        parse(&["run", "--status-secs", "0"]),
        Err(CliError::OutOfRange {
            flag: "--status-secs".to_string(),
            min: 1,
            max: MAX_STATUS_SECS,
            value: "0".to_string(),
        })
    );
}

#[test]
fn addresses_need_a_port() {
    assert_eq!(
        parse(&["run", "--listen", "127.0.0.1"]),
        Err(CliError::NotAnAddress {
            flag: "--listen".to_string(),
            value: "127.0.0.1".to_string(),
        })
    );
    for not_a_peer in [
        "localhost",
        "localhost:",
        ":9000",
        "localhost:0",
        "a b:9000",
        "http://a:9000",
    ] {
        assert_eq!(
            parse(&["run", "--peer", not_a_peer]),
            Err(CliError::NotAnAddress {
                flag: "--peer".to_string(),
                value: not_a_peer.to_string(),
            })
        );
    }
}

#[test]
fn a_peer_is_an_address_or_a_name_to_resolve() {
    let Ok(Command::Run(config)) = parse(&[
        "run",
        "--peer",
        "10.0.0.1:9000",
        "--peer",
        "producer-0.producers:9000",
        "--peer",
        "localhost:9001",
    ]) else {
        panic!("not a run command");
    };
    assert_eq!(config.peers, vec![addr("10.0.0.1:9000")]);
    assert_eq!(
        config.peer_names,
        vec!["producer-0.producers:9000", "localhost:9001"]
    );
}

#[test]
fn only_the_tx_simulator_splits_its_accounts_over_the_producers() {
    let Ok(Command::Run(config)) = parse(&["tx-simulator", "--split-accounts"]) else {
        panic!("not a run command");
    };
    assert!(config.split_accounts);
    let Ok(Command::Run(config)) = parse(&["tx-simulator"]) else {
        panic!("not a run command");
    };
    assert!(!config.split_accounts);
    assert_eq!(
        parse(&["run", "--split-accounts"]),
        Err(CliError::UnknownFlag("--split-accounts".to_string()))
    );
}

#[test]
fn non_unicode_arguments_are_rejected() {
    use std::os::unix::ffi::OsStringExt;

    let bad = OsString::from_vec(vec![b'r', b'u', b'n', 0xff]);
    assert_eq!(
        parse_args([bad]),
        Err(CliError::NotUnicode {
            lossy: "run\u{fffd}".to_string()
        })
    );
}

#[test]
fn errors_display_their_cause() {
    assert_eq!(
        CliError::NotAnAddress {
            flag: "--peer".to_string(),
            value: "x".to_string(),
        }
        .to_string(),
        "`--peer` needs an ip:port or host:port address, got `x`"
    );
    assert_eq!(
        CliError::OutOfRange {
            flag: "--producer".to_string(),
            min: 1,
            max: 9,
            value: "0".to_string(),
        }
        .to_string(),
        "`--producer` must be between 1 and 9, got 0"
    );
}

#[test]
fn usage_names_the_default_difficulty() {
    for usage in [USAGE, TX_SIMULATOR_USAGE] {
        assert!(usage.contains(&format!("(default {DEFAULT_DIFFICULTY})")));
        assert!(usage.contains(&format!("(default {DEFAULT_BLOCK_INTERVAL_SECS})")));
        assert!(usage.contains(&format!("Every {DIFFICULTY_PERIOD_BLOCKS} blocks")));
    }
    // The least time between two payments, as a rate.
    let max_txs_per_minute = 60_000 / MIN_PAYMENT_INTERVAL.as_millis();
    assert_eq!(max_txs_per_minute, 6_000);
    assert!(TX_SIMULATOR_USAGE.contains(&format!("at most {max_txs_per_minute} a minute")));
    assert!(TX_SIMULATOR_USAGE.contains(&format!("2 to {MAX_SIMULATOR_ACCOUNTS}")));
    assert!(TX_SIMULATOR_USAGE.contains(&format!("1 to {MAX_TXS_PER_INTERVAL} (default")));
    assert!(TX_SIMULATOR_USAGE.contains(&format!(
        "(default {})",
        SimulatorConfig::default().num_accounts
    )));
    assert!(
        TX_SIMULATOR_USAGE.contains(&format!("(default {DEFAULT_TX_SIMULATOR_TXS_PER_BLOCK})"))
    );
    // The name the mining port answers the full target under when it is told none.
    assert!(USAGE.contains(&format!(
        "answers the full target under: {}\n                        (default)",
        TargetName::default().field()
    )));
}

#[test]
fn the_scheme_is_named_as_the_ledger_names_it() {
    for scheme in SignatureScheme::ALL {
        let Ok(Command::Run(config)) = parse(&["run", "--scheme", scheme.name()]) else {
            panic!("{scheme} is a scheme");
        };
        assert_eq!(config.params.schemes, SchemeSet::single(scheme));
        assert!(USAGE.contains(scheme.name()));
    }
    let error = parse(&["run", "--scheme", "rsa"]).unwrap_err();
    assert_eq!(error, CliError::UnknownScheme("rsa".to_string()));
    assert_eq!(
        error.to_string(),
        "unknown signature scheme `rsa`; the schemes: SLH-DSA-SHA2-128s SLH-BLAKE2s-128s \
         SLH-BLAKE2s-128f SLH-DSA-SHA2-128f"
    );
}

#[test]
fn the_scheme_flag_takes_several_schemes_separated_by_commas() {
    let Ok(Command::Run(config)) =
        parse(&["run", "--scheme", "SLH-BLAKE2s-128s,slh-dsa-sha2-128s"])
    else {
        panic!("two schemes parse");
    };
    assert_eq!(
        config.params.schemes,
        SchemeSet::new(&[
            SignatureScheme::SlhBlake2s128s,
            SignatureScheme::SlhDsaSha2_128s
        ])
        .unwrap()
    );

    for (value, error) in [
        (
            "SLH-DSA-SHA2-128s,SLH-BLAKE2s-128s,SLH-DSA-SHA2-128s",
            CliError::RepeatedScheme(SignatureScheme::SlhDsaSha2_128s),
        ),
        (
            "SLH-DSA-SHA2-128s,,SLH-BLAKE2s-128s",
            CliError::UnknownScheme(String::new()),
        ),
        ("", CliError::UnknownScheme(String::new())),
        (
            "SLH-DSA-SHA2-128s, SLH-BLAKE2s-128s",
            CliError::UnknownScheme(" SLH-BLAKE2s-128s".to_string()),
        ),
    ] {
        assert_eq!(parse(&["run", "--scheme", value]), Err(error), "{value:?}");
    }

    // Each usage names the flag's list form, and its example parses.
    let example = "SLH-DSA-SHA2-128s,SLH-BLAKE2s-128s";
    for usage in [USAGE, TX_SIMULATOR_USAGE] {
        assert_eq!(usage.matches("[--scheme NAME[,NAME]]").count(), 1);
        assert!(usage.contains(&format!("--scheme {example}")));
    }
    let Ok(Command::Run(config)) = parse(&["run", "--scheme", example]) else {
        panic!("the usage's example parses");
    };
    assert_eq!(
        config.params.schemes,
        SchemeSet::new(&[
            SignatureScheme::SlhDsaSha2_128s,
            SignatureScheme::SlhBlake2s128s
        ])
        .unwrap()
    );
    assert_eq!(
        CliError::RepeatedScheme(SignatureScheme::SlhDsaSha2_128s).to_string(),
        "`--scheme` names SLH-DSA-SHA2-128s more than once"
    );
}

#[test]
fn the_tx_simulator_is_a_node_without_a_pool_that_sends_payments() {
    let Ok(Command::Run(config)) = parse(&["tx-simulator", "--peer", "127.0.0.1:9000"]) else {
        panic!("tx-simulator parses");
    };
    assert!(!config.relay_txs);
    assert_eq!(config.producer_id, None);
    // 5 payments per block of 10 seconds: one every 2 seconds.
    assert_eq!(config.payment_interval, Some(Duration::from_secs(2)));
    assert_eq!(config.seed, DEFAULT_SEED);
    assert_eq!(config.peers, vec![addr("127.0.0.1:9000")]);

    let Ok(Command::Run(config)) = parse(&["tx-simulator", "--txs-per-block", "20", "--seed", "7"])
    else {
        panic!("tx-simulator flags parse");
    };
    // 20 payments per block of 10 seconds.
    assert_eq!(config.payment_interval, Some(Duration::from_millis(500)));
    assert_eq!(config.seed, 7);

    // The transaction simulator does not mine, and a producer sends no payments.
    assert_eq!(
        parse(&["tx-simulator", "--producer", "1"]),
        Err(CliError::UnknownFlag("--producer".to_string()))
    );
    assert_eq!(
        parse(&["run", "--txs-per-block", "30"]),
        Err(CliError::UnknownFlag("--txs-per-block".to_string()))
    );
    assert_eq!(
        parse(&["run", "--seed", "7"]),
        Err(CliError::UnknownFlag("--seed".to_string()))
    );
    assert!(matches!(
        parse(&["tx-simulator", "--txs-per-block", "0"]),
        Err(CliError::OutOfRange { .. })
    ));
}

/// The transaction simulator is another binary, `spq-tx-simulator`: `spq-devnet` does not know
/// its command, and it takes its flags with no command before them.
#[test]
fn the_tx_simulator_is_its_own_binary() {
    for args in [
        &["tx-simulator"][..],
        &["tx-simulator", "--txs-per-block", "20"],
    ] {
        assert_eq!(
            parse_args(args.iter().map(OsString::from)),
            Err(CliError::UnknownCommand("tx-simulator".to_string())),
            "{args:?}"
        );
    }
    let flags_alone = |args: &[&str]| parse_tx_simulator_args(args.iter().map(OsString::from));
    let Ok(Command::Run(config)) = flags_alone(&["--txs-per-block", "20"]) else {
        panic!("the simulator's flags parse alone");
    };
    assert_eq!(config.payment_interval, Some(Duration::from_millis(500)));
    let Ok(Command::Run(config)) = flags_alone(&[]) else {
        panic!("no flags is the default simulator");
    };
    assert!(!config.relay_txs && config.payment_interval.is_some());
    assert_eq!(
        flags_alone(&["run"]),
        Err(CliError::UnknownFlag("run".to_string()))
    );
    for help in ["--help", "-h"] {
        assert_eq!(flags_alone(&[help]), Ok(Command::Help));
    }
    // Each binary's usage names its own flags and not the other's.
    assert!(USAGE.contains("spq-tx-simulator --help"));
    assert!(!USAGE.contains("--txs-per-block") && !USAGE.contains("--seed"));
    assert!(
        !TX_SIMULATOR_USAGE.contains("--producer") && !TX_SIMULATOR_USAGE.contains("--mining-")
    );
}

/// The miner is another binary, `spq-miner`: a node's parser does not know a `miner` command.
#[test]
fn the_miner_command_is_not_a_node_s() {
    for args in [
        &["miner"][..],
        &["miner", "--peer", "127.0.0.1:9000"],
        &["miner", "--mining-rpc", "http://127.0.0.1:9332/"],
    ] {
        assert_eq!(
            parse(args),
            Err(CliError::UnknownCommand("miner".to_string())),
            "{args:?}"
        );
    }
    // The flags the miner that was a node took are no command's.
    for command in ["run", "tx-simulator"] {
        assert_eq!(
            parse(&[command, "--job-refresh-secs", "1"]),
            Err(CliError::UnknownFlag("--job-refresh-secs".to_string())),
            "{command}"
        );
    }
}

#[test]
fn the_metrics_address_is_an_ip_and_a_port_for_a_producer_or_the_tx_simulator() {
    for command in ["run", "tx-simulator"] {
        let Ok(Command::Run(config)) = parse(&[command, "--metrics-listen", "[::]:9100"]) else {
            panic!("{command} takes --metrics-listen");
        };
        assert_eq!(config.metrics_listen, Some(addr("[::]:9100")));
    }
    // A name is for peers only: the process binds this address itself.
    assert_eq!(
        parse(&["run", "--metrics-listen", "localhost:9100"]),
        Err(CliError::NotAnAddress {
            flag: "--metrics-listen".to_string(),
            value: "localhost:9100".to_string(),
        })
    );
    assert_eq!(
        parse(&["run", "--metrics-listen"]),
        Err(CliError::MissingValue {
            flag: "--metrics-listen".to_string(),
        })
    );
}

#[test]
fn the_tx_simulator_spreads_its_payments_per_block_over_the_block_interval() {
    // Whichever of the two flags comes first.
    for args in [
        [
            "tx-simulator",
            "--txs-per-block",
            "141",
            "--block-interval-secs",
            "60",
        ],
        [
            "tx-simulator",
            "--block-interval-secs",
            "60",
            "--txs-per-block",
            "141",
        ],
    ] {
        let Ok(Command::Run(config)) = parse(&args) else {
            panic!("{args:?} parses");
        };
        // A minute over 141 payments, to the millisecond below.
        assert_eq!(config.payment_interval, Some(Duration::from_millis(425)));
        assert_eq!(config.params.block_interval_secs, 60);
    }
    // A producer sends no payments, whatever its block interval.
    let Ok(Command::Run(config)) = parse(&["run", "--block-interval-secs", "60"]) else {
        panic!("run parses");
    };
    assert_eq!(config.payment_interval, None);

    assert_eq!(payment_interval(5, 10), Duration::from_secs(2));
    assert_eq!(payment_interval(141, 60), Duration::from_millis(425));
    assert_eq!(payment_interval(283, 180), Duration::from_millis(636));
    // One payment per block, however long the block interval: not one a minute.
    assert_eq!(payment_interval(1, 600), Duration::from_secs(600));
    assert_eq!(payment_interval(5, 3_600), Duration::from_secs(720));
    assert_eq!(payment_interval(1, 86_400), Duration::from_secs(86_400));
    // And no faster than the transaction simulator sends.
    assert_eq!(payment_interval(1_024, 1), MIN_PAYMENT_INTERVAL);
    assert_eq!(payment_interval(100, 1), MIN_PAYMENT_INTERVAL);
    assert_eq!(payment_interval(99, 1), Duration::from_millis(10));
    assert_eq!(payment_interval(50, 1), Duration::from_millis(20));
    assert_eq!(payment_interval(u64::MAX, 1), MIN_PAYMENT_INTERVAL);
}

#[test]
fn the_difficulty_is_fixed_only_when_asked() {
    for command in ["run", "tx-simulator"] {
        let Ok(Command::Run(adjusted)) = parse(&[command]) else {
            panic!("{command} parses");
        };
        assert_eq!(
            adjusted.params.difficulty_period_blocks,
            Some(DIFFICULTY_PERIOD_BLOCKS)
        );
        let Ok(Command::Run(fixed)) = parse(&[command, "--fixed-difficulty"]) else {
            panic!("{command} --fixed-difficulty parses");
        };
        assert_eq!(fixed.params.difficulty_period_blocks, None);
    }
    // It takes no value.
    assert_eq!(
        parse(&["run", "--fixed-difficulty", "yes"]),
        Err(CliError::UnknownFlag("yes".to_string()))
    );
}

#[test]
fn there_is_no_api_unless_an_address_is_given_and_every_process_takes_one() {
    for command in ["run", "tx-simulator"] {
        let Ok(Command::Run(config)) = parse(&[command]) else {
            panic!("{command} parses");
        };
        assert_eq!(config.api_listen, None);
        let Ok(Command::Run(config)) = parse(&[command, "--api-listen", "127.0.0.1:9545"]) else {
            panic!("{command} takes --api-listen");
        };
        assert_eq!(config.api_listen, Some(addr("127.0.0.1:9545")));
    }
    // A name is for peers only: the process binds this address itself.
    assert_eq!(
        parse(&["run", "--api-listen", "localhost:9545"]),
        Err(CliError::NotAnAddress {
            flag: "--api-listen".to_string(),
            value: "localhost:9545".to_string(),
        })
    );
    assert_eq!(
        parse(&["run", "--api-listen"]),
        Err(CliError::MissingValue {
            flag: "--api-listen".to_string(),
        })
    );
}

#[test]
fn test_simulator_settings_do_not_change_the_chain() {
    let Ok(Command::Run(config)) = parse(&[
        "tx-simulator",
        "--simulator-id",
        "4294967295",
        "--tx-simulator-accounts",
        "8192",
        "--simulator-settings",
        "load.json",
    ]) else {
        panic!("valid settings")
    };
    assert_eq!(config.params, default_config().params);
    assert_eq!(
        config.simulator,
        SimulatorConfig {
            id: u32::MAX,
            num_accounts: 8192,
            settings: Some(PathBuf::from("load.json"))
        }
    );
    for (flag, value, min, max) in [
        ("--simulator-id", "4294967296", 0, u64::from(u32::MAX)),
        ("--tx-simulator-accounts", "1", 2, 8192),
        ("--tx-simulator-accounts", "8193", 2, 8192),
    ] {
        assert_eq!(
            parse(&["tx-simulator", flag, value]),
            Err(CliError::OutOfRange {
                flag: flag.into(),
                value: value.into(),
                min,
                max
            })
        );
        assert_eq!(
            parse(&["run", flag, value]),
            Err(CliError::UnknownFlag(flag.into()))
        );
    }
}

#[test]
fn run_takes_the_flags_of_the_mining_port() {
    let salted = "pool:9c8e1a2b3c4d5e6f708192a3b4c5d6e7$\
                  484b71c564e202b3cd6f382cb98c289b9163499a47c5d198a00ec34f5cfa4487";
    let Ok(Command::Run(config)) = parse(&[
        "run",
        "--mining-listen",
        "127.0.0.1:9332",
        "--mining-user",
        "operator",
        "--mining-password",
        "hunter2",
        "--mining-auth",
        salted,
        "--mining-auth",
        salted,
        "--mining-cookie-file",
        "/run/spq/cookie",
        "--mining-target-name",
        "_target",
    ]) else {
        panic!("run takes the mining flags");
    };
    assert_eq!(
        config.mining_rpc,
        Some(MiningRpcConfig {
            listen: addr("127.0.0.1:9332"),
            auth: true,
            user_password: Some(("operator".to_string(), MiningPassword::new("hunter2"))),
            salted_hashes: vec![salted.to_string(), salted.to_string()],
            cookie_file: Some(PathBuf::from("/run/spq/cookie")),
            target_name: TargetName::UnderscoreTarget,
        })
    );

    let Ok(Command::Run(config)) = parse(&[
        "run",
        "--mining-listen",
        "127.0.0.1:9332",
        "--mining-no-auth",
    ]) else {
        panic!("run takes --mining-no-auth");
    };
    assert!(!config.mining_rpc.unwrap().auth);

    // The data directory may follow the port on the command line.
    let Ok(Command::Run(config)) = parse(&[
        "run",
        "--mining-listen",
        "127.0.0.1:9332",
        "--data-dir",
        "/var/lib/spq",
    ]) else {
        panic!("a data directory is a place for the cookie");
    };
    assert_eq!(config.mining_rpc.unwrap().cookie_file, None);
}

#[test]
fn mining_flags_that_make_no_port_are_refused() {
    assert_eq!(
        parse(&["run", "--mining-listen", "127.0.0.1:9332"]),
        Err(CliError::Mining(MiningFlagsError::NoCredential))
    );
    assert_eq!(
        parse(&["run", "--mining-user", "operator", "--mining-password", "x"]),
        Err(CliError::Mining(MiningFlagsError::WithoutListen {
            flag: "--mining-user"
        }))
    );
    assert_eq!(
        parse(&["run", "--mining-listen", "localhost:9332"]),
        Err(CliError::NotAnAddress {
            flag: "--mining-listen".to_string(),
            value: "localhost:9332".to_string(),
        })
    );
    assert_eq!(
        CliError::Mining(MiningFlagsError::UserWithoutPassword).to_string(),
        "`--mining-user` needs `--mining-password`"
    );
    // The transaction simulator does not serve the mining calls.
    for command in ["tx-simulator"] {
        for flag in [
            "--mining-listen",
            "--mining-user",
            "--mining-password",
            "--mining-auth",
            "--mining-cookie-file",
            "--mining-no-auth",
            "--mining-target-name",
        ] {
            assert_eq!(
                parse(&[command, flag, "x"]),
                Err(CliError::UnknownFlag(flag.to_string())),
                "{command} {flag}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn a_mining_password_that_is_not_utf8_is_refused_without_showing_it() {
    use std::os::unix::ffi::OsStringExt;

    let not_utf8 = OsString::from_vec(b"s3cr\xffet".to_vec());
    let args = |flag: &str| {
        vec![
            OsString::from("run"),
            OsString::from(flag),
            not_utf8.clone(),
        ]
    };
    let error = parse_args(args("--mining-password")).unwrap_err();
    assert_eq!(error, CliError::MiningPasswordNotUnicode);
    assert_eq!(
        error.to_string(),
        "the value of `--mining-password` is not UTF-8"
    );
    // The value of another flag is shown, as before.
    assert_eq!(
        parse_args(args("--mining-user")),
        Err(CliError::NotUnicode {
            lossy: "s3cr\u{fffd}et".to_string()
        })
    );
}

#[test]
fn a_mining_password_misplaced_on_the_command_line_is_never_shown() {
    let inline = "`--mining-password` takes its value as the next argument, not after `=`";
    // In one argument with its flag: as a flag of any command, as the value of a flag that
    // would show a bad value, and as the command.
    for args in [
        &["run", "--mining-password=hunter2"][..],
        &["tx-simulator", "--mining-password=hunter2"],
        &["miner", "--mining-password=hunter2"],
        &["run", "--mining-listen", "--mining-password=hunter2"],
        &["run", "--difficulty", "--mining-password=hunter2"],
        &["run", "--scheme", "--mining-password=hunter2"],
        &["run", "--data-dir", "--mining-password=hunter2"],
        &["--mining-password=hunter2", "run"],
    ] {
        let error = parse(args).unwrap_err();
        assert_eq!(error, CliError::MiningPasswordInline, "{args:?}");
        assert_eq!(error.to_string(), inline);
    }
    // After a flag that took `--mining-password` for its own value.
    assert_eq!(
        parse(&["run", "--mining-user", "--mining-password", "hunter2"]),
        Err(CliError::MissingValue {
            flag: "--mining-user".to_string()
        })
    );
    // With the flags the wrong way round, where the password would be read as a flag.
    assert_eq!(
        parse(&["run", "--mining-password", "--mining-user", "hunter2"]),
        Err(CliError::MissingValue {
            flag: "--mining-password".to_string()
        })
    );
    // A password that does not start with `--` is taken, a single dash included.
    let Ok(Command::Run(config)) = parse(&[
        "run",
        "--mining-listen",
        "127.0.0.1:9332",
        "--mining-user",
        "pool",
        "--mining-password",
        "-hunter2",
    ]) else {
        panic!("a password may start with one dash");
    };
    assert_eq!(
        config.mining_rpc.unwrap().user_password,
        Some(("pool".to_string(), MiningPassword::new("-hunter2")))
    );
}

#[cfg(unix)]
#[test]
fn an_inline_mining_password_that_is_not_utf8_is_not_shown() {
    use std::os::unix::ffi::OsStringExt;

    let inline = OsString::from_vec(b"--mining-password=s3cr\xffet".to_vec());
    assert_eq!(
        parse_args([OsString::from("run"), inline]),
        Err(CliError::MiningPasswordNotUnicode)
    );
}
