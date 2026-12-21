//! The pod entrypoint (`deploy/k8s/entrypoint.sh`) builds command lines the binary accepts:
//! producer <i> is number i + 1 and dials the producers before it by name, and the
//! transaction simulator, an API node, a syncing node and the prover dial all of them. A proving
//! worker dials the prover alone. A producer given who may call it serves the mining calls, and a
//! miner is no node: it is given one producer's mining port and a credential.
//! Over several clusters (deploy/helm/starknet-l1) a producer is given its number and every
//! node its peers, and a miner its producer's number and URL.

#![expect(
    clippy::unwrap_used,
    reason = "a helper of a flow test fails the test by panicking"
)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command as Process;
use std::time::Duration;

use starknet_pq_devnet::chain_params::{DEFAULT_FEE_PARAMS, reward_address};
use starknet_pq_devnet::cli::{Command, parse_args};
use starknet_pq_devnet::devnet_producer::DevnetConfig;
use starknet_pq_devnet::mining_rpc_config::DEFAULT_MINING_LISTEN;
use starknet_pq_devnet::rpc_miner_config::{
    RpcMinerCommand, RpcMinerConfig, RpcMinerCredential, parse_rpc_miner_args,
};
use starknet_pq_p2p::scheme_set::SchemeSet;
use starknet_pq_p2p::transaction::SignatureScheme;
use starknet_pq_p2p::units::NetworkId;
use starknet_pq_proof_verifier::ProofFormat;
use starknet_pq_tx_simulator::simulator::SimulatorConfig;
use starknet_pq_tx_simulator::tx_simulator::TxSimulatorConfig;
use starknet_pq_tx_simulator::tx_simulator_cli::parse_tx_simulator_args;

/// Runs the entrypoint with `env` on top of a network of three producers, asking it to print
/// its command line: the words after the program name, or the error it printed. The program
/// must be `spq-devnet`.
fn entrypoint(env: &[(&str, &str)]) -> Result<Vec<String>, String> {
    let mut words = command_line(env)?.into_iter();
    assert_eq!(words.next().as_deref(), Some("spq-devnet"));
    Ok(words.collect())
}

/// The whole command line the entrypoint prints for `env`, the program included, or the error
/// it printed.
fn command_line(env: &[(&str, &str)]) -> Result<Vec<String>, String> {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../deploy/k8s/entrypoint.sh");
    let output = Process::new("bash")
        .arg(script)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs([
            ("NETWORK", "7"),
            ("DIFFICULTY", "5000"),
            ("SCHEME", "SLH-BLAKE2s-128s"),
            ("PRODUCERS", "3"),
            ("SPQ_PRINT_COMMAND", "1"),
        ])
        .envs(env.iter().copied())
        .output()
        .unwrap();
    if !output.status.success() {
        return Err(String::from_utf8(output.stderr).unwrap());
    }
    let line = String::from_utf8(output.stdout).unwrap();
    Ok(line.split_whitespace().map(str::to_string).collect())
}

/// The text of `name` under `deploy/k8s`.
fn manifest(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../deploy/k8s")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

/// What the entrypoint starts for `env`, read by its program's own parser: a node of
/// `spq-devnet`, or the transaction simulator of `spq-tx-simulator`, which takes its flags
/// alone.
enum Started {
    Node(DevnetConfig),
    TxSimulator(TxSimulatorConfig),
}

fn started(env: &[(&str, &str)]) -> Started {
    let words = command_line(env).unwrap();
    let (program, args) = words.split_first().unwrap();
    let args = args.iter().map(Into::into);
    match program.as_str() {
        "spq-devnet" => match parse_args(args) {
            Ok(Command::Run(config)) => Started::Node(*config),
            other => panic!("{words:?} parsed as {other:?}"),
        },
        "spq-tx-simulator" => match parse_tx_simulator_args(args) {
            Ok(Command::Run(config)) => Started::TxSimulator(*config),
            other => panic!("{words:?} parsed as {other:?}"),
        },
        other => panic!("{other} is no node's program"),
    }
}

/// The configuration of the node the entrypoint starts for `env`: `spq-devnet`'s, or the
/// transaction simulator's own node.
fn parsed(env: &[(&str, &str)]) -> DevnetConfig {
    match started(env) {
        Started::Node(config) => config,
        Started::TxSimulator(config) => config.node,
    }
}

/// The simulator's own settings the entrypoint starts the transaction simulator with for `env`.
fn parsed_simulator(env: &[(&str, &str)]) -> SimulatorConfig {
    match started(env) {
        Started::TxSimulator(config) => config.simulator,
        Started::Node(_) => panic!("{env:?} starts no transaction simulator"),
    }
}

#[test]
fn a_producer_pod_mines_and_dials_the_producers_before_it() {
    let first = parsed(&[("ROLE", "producer"), ("POD_NAME", "producer-0")]);
    assert!(first.produce_blocks);
    assert!(first.peer_names.is_empty() && first.peers.is_empty());
    assert_eq!(first.listen, "0.0.0.0:9000".parse().unwrap());
    assert_eq!(first.data_dir, Some("/data".into()));
    assert_eq!(first.params.network, NetworkId(7));
    assert_eq!(first.params.difficulty, 5000);
    assert_eq!(
        first.params.schemes,
        SchemeSet::single(SignatureScheme::SlhBlake2s128s)
    );
    assert!(first.relay_txs);
    assert_eq!(first.metrics_listen, Some("0.0.0.0:9464".parse().unwrap()));

    let third = parsed(&[("ROLE", "producer"), ("POD_NAME", "producer-2")]);
    assert_eq!(
        third.peer_names,
        vec!["producer-0.producers:9000", "producer-1.producers:9000"]
    );
    assert_eq!(third.params, first.params);
}

#[test]
fn the_tx_simulator_pod_dials_every_producer_and_splits_its_accounts() {
    // Its own binary, which takes the node's flags with no command word before them.
    let words = command_line(&[("ROLE", "tx-simulator")]).unwrap();
    assert_eq!(words[0], "spq-tx-simulator");
    assert!(words[1].starts_with("--"), "{words:?}");
    let env = [("ROLE", "tx-simulator"), ("TXS_PER_BLOCK", "2")];
    let (tx_simulator, simulator) = (parsed(&env), parsed_simulator(&env));
    assert!(!tx_simulator.produce_blocks);
    assert!(!tx_simulator.relay_txs && simulator.split_accounts);
    // Two payments per block of the default 20 seconds.
    assert_eq!(simulator.payment_interval, Duration::from_secs(10));
    assert_eq!(
        tx_simulator.peer_names,
        vec![
            "producer-0.producers:9000",
            "producer-1.producers:9000",
            "producer-2.producers:9000"
        ]
    );
    // The names follow the StatefulSet, the Service and the port.
    let renamed_env = [
        ("ROLE", "tx-simulator"),
        ("SPLIT_ACCOUNTS", "false"),
        ("PRODUCER_PREFIX", "bp"),
        ("PEER_DOMAIN", "bps.spq.svc.cluster.local"),
        ("PORT", "9100"),
    ];
    let renamed = parsed(&renamed_env);
    assert!(!parsed_simulator(&renamed_env).split_accounts);
    assert_eq!(renamed.peer_names[2], "bp-2.bps.spq.svc.cluster.local:9100");
    assert_eq!(renamed.listen, "0.0.0.0:9100".parse().unwrap());
}

#[test]
fn test_simulator_pods_isolate_their_keys_and_mount_live_settings() {
    let simulator = parsed_simulator(&[
        ("ROLE", "tx-simulator"),
        ("PRODUCER_NUMBER", "3"),
        ("POD_NAME", "simulator-2"),
        ("SIMULATOR_SETTINGS", "/load/settings.json"),
        ("TXS_PER_BLOCK", "ignored"),
    ]);
    assert_eq!(simulator.id, (3 << 16) | 2);
    assert_eq!(
        simulator.settings,
        Some(PathBuf::from("/load/settings.json"))
    );
    for (key, value) in [
        ("PRODUCER_NUMBER", "65536"),
        ("POD_NAME", "simulator-65536"),
        ("POD_NAME", "simulator-bad"),
    ] {
        let result = entrypoint(&[
            ("ROLE", "tx-simulator"),
            ("PRODUCERS", "65536"),
            ("PEERS", ""),
            (key, value),
        ]);
        assert_eq!(
            result.unwrap_err(),
            "invalid simulator cluster or pod ordinal\n"
        );
    }
}

#[test]
fn an_api_pod_serves_the_api_and_relays() {
    let api = parsed(&[("ROLE", "api")]);
    assert_eq!(api.api_listen, Some("0.0.0.0:9545".parse().unwrap()));
    // Not the transaction simulator: a node that follows the chain and relays the transactions
    // it is sent, and that produces for the miners that call it, as every node.
    assert!(api.produce_blocks);
    assert!(api.relay_txs);
    assert_eq!(
        api.peer_names,
        vec![
            "producer-0.producers:9000",
            "producer-1.producers:9000",
            "producer-2.producers:9000"
        ]
    );
    assert_eq!(api.listen, "0.0.0.0:9000".parse().unwrap());
    assert_eq!(api.data_dir, Some("/data".into()));
    assert_eq!(api.metrics_listen, Some("0.0.0.0:9464".parse().unwrap()));
    // The same network as the producers it follows.
    let producer = parsed(&[("ROLE", "producer"), ("POD_NAME", "producer-0")]);
    assert_eq!(api.params, producer.params);

    let moved = parsed(&[("ROLE", "api"), ("API_PORT", "8080")]);
    assert_eq!(moved.api_listen, Some("0.0.0.0:8080".parse().unwrap()));
    // No other pod serves the API, whatever the shared configuration says.
    for role in [
        &[("ROLE", "tx-simulator")][..],
        &[("ROLE", "producer"), ("POD_NAME", "producer-0")],
        &[("ROLE", "sync")],
    ] {
        let mut env = role.to_vec();
        env.push(("API_PORT", "9545"));
        assert_eq!(parsed(&env).api_listen, None);
    }
    for role in ["prover", "prover-worker"] {
        let words = command_line(&[("ROLE", role), ("API_PORT", "9545")]).unwrap();
        assert!(
            !words.iter().any(|word| word == "--api-listen"),
            "{words:?}"
        );
    }
}

#[test]
fn every_node_s_pod_serves_metrics_unless_the_port_is_zero() {
    let tx_simulator = parsed(&[("ROLE", "tx-simulator")]);
    assert_eq!(
        tx_simulator.metrics_listen,
        Some("0.0.0.0:9464".parse().unwrap())
    );
    let moved = parsed(&[("ROLE", "tx-simulator"), ("METRICS_PORT", "9500")]);
    assert_eq!(moved.metrics_listen, Some("0.0.0.0:9500".parse().unwrap()));
    for role in [
        &[("ROLE", "tx-simulator")][..],
        &[("ROLE", "producer"), ("POD_NAME", "producer-1")],
        &[("ROLE", "api")],
    ] {
        let mut env = role.to_vec();
        env.push(("METRICS_PORT", "0"));
        assert_eq!(parsed(&env).metrics_listen, None);
    }
}

/// The manifests name the metrics port in four places that must agree with the entrypoint's
/// default: the shared configuration, and each pod's container port and scrape annotation.
#[test]
fn the_manifests_agree_on_the_metrics_port() {
    assert!(manifest("config.yaml").contains("\n  METRICS_PORT: \"9464\"\n"));
    for pods in [
        "producers.yaml",
        "miner.yaml",
        "tx-simulator.yaml",
        "api.yaml",
        "prover/prover.yaml",
        "prover/syncer.yaml",
    ] {
        let pods = manifest(pods);
        assert!(pods.contains("            - name: metrics\n              containerPort: 9464\n"));
        assert!(pods.contains("        prometheus.io/port: \"9464\"\n"));
    }
    assert!(manifest("pod-monitoring.yaml").contains("    - port: metrics\n"));
    // A miner is no node: its one port is the metrics port, and it has none to probe.
    let miner = manifest("miner.yaml");
    assert_eq!(miner.matches("containerPort").count(), 1);
    assert!(!miner.contains("Probe:"));
}

/// Each pod with a node (producers, transaction simulator, API node, prover) keeps its chain on a
/// persistent volume and reads it back before it opens its port, so each has the same startup
/// probe: 15 minutes before the kubelet restarts it. A liveness probe alone would restart a pod
/// that is still reading a long chain. The syncer starts from an empty chain, with the same
/// probe.
#[test]
fn every_pod_has_fifteen_minutes_to_open_its_port() {
    let startup_probe = "          startupProbe:\n            tcpSocket:\n              port: p2p\n            periodSeconds: 10\n            failureThreshold: 90\n";
    for pods in [
        "producers.yaml",
        "tx-simulator.yaml",
        "api.yaml",
        "prover/prover.yaml",
        "prover/syncer.yaml",
    ] {
        let text = manifest(pods);
        assert!(
            text.contains(startup_probe),
            "{pods} lacks the 15-minute startup probe on the p2p port, exactly as the others have it"
        );
        assert!(
            !text.contains("initialDelaySeconds"),
            "{pods} delays a probe where the startup probe should wait"
        );
    }
}

/// The API port is named in the shared configuration, which the entrypoint reads, and in the
/// manifests, which do not read it: the container port, and the load balancer's health check.
/// Each Service sends to the container port by its name.
#[test]
fn the_manifests_agree_on_the_api_port() {
    assert!(manifest("config.yaml").contains("\n  API_PORT: \"9545\"\n"));
    let api = manifest("api.yaml");
    assert!(api.contains("            - name: api\n              containerPort: 9545\n"));
    assert!(api.contains("      port: 9545\n      targetPort: api\n"));
    assert!(api.contains("              path: /health\n              port: api\n"));
    let ingress = manifest("api-ingress.yaml");
    assert!(ingress.contains("    requestPath: /health\n    port: 9545\n"));
    assert!(ingress.contains("      port: 9545\n      targetPort: api\n"));
    // The Ingress redirects HTTP to HTTPS through the FrontendConfig the same file defines.
    assert!(ingress.contains(
        "kind: FrontendConfig\nmetadata:\n  name: api\nspec:\n  redirectToHttps:\n    enabled: true\n"
    ));
    assert!(ingress.contains("    networking.gke.io/v1beta1.FrontendConfig: api\n"));
    // Both Services select the API pods.
    assert!(api.contains("  selector:\n    app: spq-api\n"));
    assert!(ingress.contains("  selector:\n    app: spq-api\n"));
}

/// A manifest that is not in the kustomization is not deployed, and a pod whose label is not
/// in the pod monitoring is not scraped.
#[test]
fn every_kind_of_pod_is_deployed_and_scraped() {
    let kustomization = manifest("kustomization.yaml");
    for (pods, role, app) in [
        ("producers.yaml", "producer", "spq-producer"),
        ("miner.yaml", "miner", "spq-miner"),
        ("tx-simulator.yaml", "tx-simulator", "spq-tx-simulator"),
        ("api.yaml", "api", "spq-api"),
    ] {
        assert!(kustomization.contains(&format!("\n  - {pods}\n")), "{pods}");
        let pods = manifest(pods);
        assert!(pods.contains(&format!(
            "            - name: ROLE\n              value: {role}\n"
        )));
        assert!(pods.contains(&format!("        app: {app}\n")));
    }
    // The prover's, applied on their own.
    let prover_kustomization = manifest("prover/kustomization.yaml");
    for (pods, role, app) in [
        ("prover/prover.yaml", "prover", "spq-prover"),
        ("prover/prover.yaml", "prover-worker", "spq-prover-worker"),
        ("prover/syncer.yaml", "sync", "spq-syncer"),
    ] {
        let file = pods.trim_start_matches("prover/");
        assert!(
            prover_kustomization.contains(&format!("\n  - {file}\n")),
            "{pods}"
        );
        let pods = manifest(pods);
        assert!(pods.contains(&format!(
            "            - name: ROLE\n              value: {role}\n"
        )));
        assert!(pods.contains(&format!("        app: {app}\n")));
    }
    // Every pod with a node is scraped, and so is a miner; a proving worker serves no metrics.
    assert!(manifest("pod-monitoring.yaml").contains(
        "        values: [spq-producer, spq-miner, spq-tx-simulator, spq-api, spq-prover, \
         spq-syncer]\n"
    ));
}

#[test]
fn test_the_network_s_block_interval_and_start_difficulty_reach_every_pod() {
    let settings = [
        ("BLOCK_INTERVAL_SECS", "60"),
        ("MIN_PRICE", "7"),
        ("MAX_PRICE", "99"),
        ("TXS_PER_BLOCK", "141"),
    ];
    let mut producer_env = vec![("ROLE", "producer"), ("POD_NAME", "producer-1")];
    producer_env.extend(settings);
    let mut tx_simulator_env = vec![("ROLE", "tx-simulator")];
    tx_simulator_env.extend(settings);
    let (producer, tx_simulator) = (parsed(&producer_env), parsed(&tx_simulator_env));
    // All are of the same network.
    assert_eq!(producer.params, tx_simulator.params);
    assert_eq!(producer.params.block_interval_secs, 60);
    assert_eq!(producer.params.fee_params.min_price().0, 7);
    assert_eq!(producer.params.fee_params.max_price().0, 99);
    assert_eq!(producer.params.difficulty, 5000);
    // A pod's difficulty is adjusted: the entrypoint has no way to fix it.
    assert_eq!(producer.params.difficulty_period_blocks, Some(60));
    // 141 payments per block of a minute.
    assert_eq!(
        parsed_simulator(&tx_simulator_env).payment_interval,
        Duration::from_millis(425)
    );

    // What is not set is the binary's default.
    let default_env = [("ROLE", "tx-simulator"), ("DIFFICULTY", "")];
    let default = parsed(&default_env);
    assert_eq!(default.params.block_interval_secs, 20);
    assert_eq!(default.params.difficulty, 36_000_000);
    assert_eq!(default.params.fee_params, DEFAULT_FEE_PARAMS);
    assert_eq!(
        parsed_simulator(&default_env).payment_interval,
        Duration::from_secs(4)
    );
}

/// `config.yaml` is the environment of every pod: with it the entrypoint starts the network
/// its comments describe.
#[test]
fn test_the_network_configuration_sets_twenty_seconds_per_block_without_the_simulator_load() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../deploy/k8s/config.yaml");
    let config = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    // The entries of `data`: two spaces, a name in capitals, a value.
    let entries: Vec<(&str, &str)> = config
        .lines()
        .filter_map(|line| line.strip_prefix("  ")?.split_once(": "))
        .filter(|(name, _)| {
            name.chars()
                .all(|character| character.is_ascii_uppercase() || character == '_')
        })
        .map(|(name, value)| (name, value.trim_matches('"')))
        .collect();
    let names: Vec<&str> = entries.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        [
            "NETWORK",
            "BLOCK_INTERVAL_SECS",
            "DIFFICULTY",
            "MIN_PRICE",
            "MAX_PRICE",
            "SCHEME",
            "PRODUCERS",
            "PORT",
            "STATUS_SECS",
            "METRICS_PORT",
            "API_PORT",
            "MINING_PORT",
            "PROOFS",
            "REPLACE_SIGNATURES",
            "PROVER_WORKERS_PORT",
        ]
    );
    let mut tx_simulator_env = vec![("ROLE", "tx-simulator")];
    tx_simulator_env.extend(entries.iter().copied());
    let tx_simulator = parsed(&tx_simulator_env);
    assert_eq!(tx_simulator.params.network, NetworkId(1));
    assert_eq!(
        tx_simulator.params.schemes,
        SchemeSet::single(SignatureScheme::SlhBlake2s128s)
    );
    assert_eq!(tx_simulator.params.block_interval_secs, 20);
    assert_eq!(tx_simulator.params.difficulty_period_blocks, Some(60));
    assert_eq!(tx_simulator.params.difficulty, 36_000_000);
    assert_eq!(tx_simulator.params.fee_params, DEFAULT_FEE_PARAMS);
    assert_eq!(tx_simulator.api_listen, None);
    assert_eq!(tx_simulator.peer_names.len(), 3);
    assert_eq!(
        tx_simulator.metrics_listen,
        Some("0.0.0.0:9464".parse().unwrap())
    );
    // A miner pod takes the same file: of its entries it reads the number of producers, the
    // mining port and the status interval.
    let mut miner_env = vec![("ROLE", "miner"), ("POD_NAME", "miner-0")];
    miner_env.extend(entries.iter().copied());
    let miner = parsed_miner(&miner_env);
    assert_eq!(miner.endpoint.host_and_port(), "producer-0.producers:9550");
    // So does the API pod, which serves the API where the file says.
    let mut api_env = vec![("ROLE", "api")];
    api_env.extend(entries.iter().copied());
    let api = parsed(&api_env);
    assert_eq!(api.params, tx_simulator.params);
    assert_eq!(api.api_listen, Some("0.0.0.0:9545".parse().unwrap()));
    // Every node verifies proofs of the standard format, and drops the signatures they cover.
    for node in [&tx_simulator, &api] {
        assert_eq!(node.proof_format, Some(ProofFormat::Standard));
        assert!(node.replace_proven_signatures);
    }
    // But producer 0, which keeps them for a node that syncs by signatures.
    let mut producer_env = vec![("ROLE", "producer"), ("POD_NAME", "producer-0")];
    producer_env.extend(entries.iter().copied());
    assert!(!parsed(&producer_env).replace_proven_signatures);
    // The prover listens for its workers where the workers dial it.
    let mut prover_env = vec![("ROLE", "prover")];
    prover_env.extend(entries.iter().copied());
    let prover = command_line(&prover_env).unwrap().join(" ");
    assert!(prover.contains("--workers-listen 0.0.0.0:9100"), "{prover}");
    let mut worker_env = vec![("ROLE", "prover-worker")];
    worker_env.extend(entries.iter().copied());
    assert_eq!(
        command_line(&worker_env).unwrap(),
        ["spq-prover", "work", "--prover", "prover-0.provers:9100"]
    );
    assert!(manifest("prover/prover.yaml").contains("    - name: workers\n      port: 9100\n"));
    assert!(
        manifest("prover/prover.yaml")
            .contains("            - name: workers\n              containerPort: 9100\n")
    );
}

#[test]
fn a_pod_outside_the_network_is_refused() {
    let beyond = entrypoint(&[("ROLE", "producer"), ("POD_NAME", "producer-3")]);
    assert!(beyond.unwrap_err().contains("not one of the 3 producers"));
    let unnamed = entrypoint(&[("ROLE", "producer")]);
    assert!(unnamed.unwrap_err().contains("POD_NAME"));
    let other_role = entrypoint(&[("ROLE", "observer")]);
    assert!(other_role.unwrap_err().contains("ROLE must be"));
}

#[test]
fn a_sync_pod_follows_every_producer_and_serves_nothing() {
    let sync = parsed(&[("ROLE", "sync")]);
    assert_eq!(sync.api_listen, None);
    assert_eq!(
        sync.peer_names,
        vec![
            "producer-0.producers:9000",
            "producer-1.producers:9000",
            "producer-2.producers:9000"
        ]
    );
    assert_eq!(sync.data_dir, Some("/data".into()));
    assert_eq!(sync.metrics_listen, Some("0.0.0.0:9464".parse().unwrap()));
    // It produces for the miners that call it, as every node; no miner calls it.
    assert!(sync.produce_blocks);
    let producer = parsed(&[("ROLE", "producer"), ("POD_NAME", "producer-0")]);
    assert_eq!(sync.params, producer.params);
}

/// `PROOFS` is the format every node verifies, the same for all of them; a miner is no node
/// and takes none.
#[test]
fn every_node_takes_the_network_s_proof_format() {
    let nodes = [
        &[("ROLE", "producer"), ("POD_NAME", "producer-1")][..],
        &[("ROLE", "tx-simulator")],
        &[("ROLE", "api")],
        &[("ROLE", "sync")],
    ];
    for (proofs, format) in [
        (None, Some(ProofFormat::Standard)),
        (Some("standard"), Some(ProofFormat::Standard)),
        (Some("insecure-test"), Some(ProofFormat::InsecureTest)),
        (Some("none"), None),
    ] {
        for node in nodes {
            let mut env = node.to_vec();
            if let Some(proofs) = proofs {
                env.push(("PROOFS", proofs));
            }
            assert_eq!(parsed(&env).proof_format, format, "{env:?}");
        }
        // The miner's command line takes no proof flag, whatever the setting.
        let mut miner = vec![("ROLE", "miner"), ("POD_NAME", "miner-0")];
        if let Some(proofs) = proofs {
            miner.push(("PROOFS", proofs));
        }
        let words = miner_entrypoint(&miner);
        assert!(
            !words
                .iter()
                .any(|word| word == "--insecure-test-proofs" || word == "--no-proofs"),
            "{words:?}"
        );
    }
    let other = entrypoint(&[("ROLE", "api"), ("PROOFS", "fast")]);
    assert!(
        other
            .unwrap_err()
            .contains("PROOFS must be standard, insecure-test or none")
    );
}

/// `REPLACE_SIGNATURES` drops the signatures the proven chain covers on every node that may,
/// but producer 0, which keeps them for a node that syncs by signatures. The miner and the
/// prover take no such flag.
#[test]
fn every_node_but_producer_0_replaces_signatures_when_set() {
    for (setting, replaces) in [(None, false), (Some("false"), false), (Some("true"), true)] {
        let with = |env: &[(&'static str, &'static str)]| {
            let mut env = env.to_vec();
            env.extend(setting.map(|setting| ("REPLACE_SIGNATURES", setting)));
            env
        };
        for node in [
            &[("ROLE", "producer"), ("POD_NAME", "producer-1")][..],
            &[("ROLE", "producer"), ("POD_NAME", "producer-2")],
            &[("ROLE", "tx-simulator")],
            &[("ROLE", "api")],
            &[("ROLE", "sync")],
        ] {
            assert_eq!(
                parsed(&with(node)).replace_proven_signatures,
                replaces,
                "{node:?}"
            );
        }
        let producer_0 = [("ROLE", "producer"), ("POD_NAME", "producer-0")];
        assert!(!parsed(&with(&producer_0)).replace_proven_signatures);
        for no_such_flag in [
            &[("ROLE", "prover")][..],
            &[("ROLE", "miner"), ("POD_NAME", "miner-0")],
        ] {
            let words = command_line(&with(no_such_flag)).unwrap();
            assert!(
                !words.iter().any(|word| word == "--replace-signatures"),
                "{words:?}"
            );
        }
    }
    // With no proofs there is nothing to replace: the setting is left out, and the node
    // starts.
    for node in [
        &[("ROLE", "producer"), ("POD_NAME", "producer-1")][..],
        &[("ROLE", "tx-simulator")],
        &[("ROLE", "api")],
        &[("ROLE", "sync")],
    ] {
        let mut env = node.to_vec();
        env.extend([("PROOFS", "none"), ("REPLACE_SIGNATURES", "true")]);
        let config = parsed(&env);
        assert_eq!(config.proof_format, None, "{env:?}");
        assert!(!config.replace_proven_signatures, "{env:?}");
    }
    let other = entrypoint(&[("ROLE", "api"), ("REPLACE_SIGNATURES", "yes")]);
    assert!(
        other
            .unwrap_err()
            .contains("REPLACE_SIGNATURES must be true or false, got yes")
    );
}

/// The prover runs `spq-prover prove`: its own flags, then those of the devnet node it is,
/// which `spq-devnet run` takes.
#[test]
fn the_prover_pod_proves_with_workers_and_dials_every_producer() {
    let words = command_line(&[("ROLE", "prover")]).unwrap();
    assert_eq!(&words[..2], ["spq-prover", "prove"]);
    let at = words
        .iter()
        .position(|word| word == "--workers-listen")
        .unwrap();
    assert_eq!(words[at + 1], "0.0.0.0:9100");
    // Without its own flags, the rest is a devnet node that follows the chain.
    let mut node_words = vec!["run".to_string()];
    node_words.extend(words[2..at].iter().chain(&words[at + 2..]).cloned());
    let node = match parse_args(node_words.iter().map(Into::into)) {
        Ok(Command::Run(config)) => *config,
        other => panic!("{node_words:?} parsed as {other:?}"),
    };
    assert_eq!(
        node.peer_names,
        vec![
            "producer-0.producers:9000",
            "producer-1.producers:9000",
            "producer-2.producers:9000"
        ]
    );
    assert_eq!(node.data_dir, Some("/data".into()));
    let producer = parsed(&[("ROLE", "producer"), ("POD_NAME", "producer-0")]);
    assert_eq!(node.params, producer.params);

    // The range flags come from the environment, only when set; the format from `PROOFS`.
    let set = command_line(&[
        ("ROLE", "prover"),
        ("PROVER_WORKERS_PORT", "9200"),
        ("RANGE_SIGNATURES", "48"),
        ("RANGE_BLOCKS", "60"),
        ("RANGE_DEPTH", "3"),
        ("RANGES_IN_FLIGHT", "8"),
        ("REORG_DEPTH", "50"),
        ("PROOFS", "insecure-test"),
    ])
    .unwrap()
    .join(" ");
    for flags in [
        "--workers-listen 0.0.0.0:9200",
        "--range-signatures 48",
        "--range-blocks 60",
        "--range-depth 3",
        "--ranges-in-flight 8",
        "--reorg-depth 50",
        "--insecure-test-proofs",
    ] {
        assert!(set.contains(flags), "{flags} in {set}");
    }
    assert!(
        !words
            .iter()
            .any(|word| word.starts_with("--range") || word == "--reorg-depth")
    );
    let none = command_line(&[("ROLE", "prover"), ("PROOFS", "none")]);
    assert!(none.unwrap_err().contains("a prover makes proofs"));
}

#[test]
fn a_proving_worker_pod_dials_the_prover_alone() {
    assert_eq!(
        command_line(&[("ROLE", "prover-worker")]).unwrap(),
        ["spq-prover", "work", "--prover", "prover-0.provers:9100"]
    );
    assert_eq!(
        command_line(&[
            ("ROLE", "prover-worker"),
            ("PROVER_WORKERS_PORT", "9200"),
            ("PROOFS", "insecure-test"),
        ])
        .unwrap(),
        [
            "spq-prover",
            "work",
            "--prover",
            "prover-0.provers:9200",
            "--insecure-test-proofs"
        ]
    );
    let none = command_line(&[("ROLE", "prover-worker"), ("PROOFS", "none")]);
    assert!(none.unwrap_err().contains("a prover-worker makes proofs"));
}

/// A user and a salted hash of a password, as `MINING_AUTH` holds them.
const MINING_AUTH: &str =
    "miner:0f1e2d3c$00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
/// An address a miner is told to pay in place of its producer's: 1000, in 64 hex digits.
const OTHER_REWARD_ADDRESS: &str =
    "00000000000000000000000000000000000000000000000000000000000003e8";

/// The words after the program name of the entrypoint's command line for `env`, whose program
/// must be `spq-miner`.
fn miner_entrypoint(env: &[(&str, &str)]) -> Vec<String> {
    let mut words = command_line(env).unwrap().into_iter();
    assert_eq!(words.next().as_deref(), Some("spq-miner"));
    words.collect()
}

/// The miner that the entrypoint's command line for `env` runs.
fn parsed_miner(env: &[(&str, &str)]) -> RpcMinerConfig {
    let words = miner_entrypoint(env);
    let args: Vec<_> = words.iter().map(Into::into).collect();
    match parse_rpc_miner_args(&args) {
        Ok(RpcMinerCommand::Run(config)) => *config,
        Ok(RpcMinerCommand::Help) => panic!("{words:?} asks for the usage"),
        Err(error) => panic!("{words:?} is refused: {error}"),
    }
}

#[test]
fn a_producer_pod_serves_the_mining_calls_to_the_cluster_only_when_told_who_may_call() {
    // Otherwise on localhost alone, behind the cookie in its data directory, as every node.
    let closed = parsed(&[("ROLE", "producer"), ("POD_NAME", "producer-1")]);
    let on_localhost = closed.mining_rpc.unwrap();
    assert_eq!(on_localhost.listen, DEFAULT_MINING_LISTEN);
    assert!(on_localhost.salted_hashes.is_empty());
    // The port alone opens nothing to the cluster: there would be nobody to serve.
    let port_alone = parsed(&[
        ("ROLE", "producer"),
        ("POD_NAME", "producer-1"),
        ("MINING_PORT", "9550"),
    ]);
    assert_eq!(port_alone.mining_rpc.unwrap().listen, DEFAULT_MINING_LISTEN);

    let open = parsed(&[
        ("ROLE", "producer"),
        ("POD_NAME", "producer-1"),
        ("MINING_AUTH", MINING_AUTH),
    ]);
    let mining_rpc = open
        .mining_rpc
        .expect("the producer serves the mining calls");
    assert_eq!(mining_rpc.listen, "0.0.0.0:9550".parse().unwrap());
    assert!(mining_rpc.auth);
    assert_eq!(mining_rpc.salted_hashes, vec![MINING_AUTH.to_string()]);
    assert!(mining_rpc.user_password.is_none());
    assert_eq!(mining_rpc.cookie_file, None);
    // It is the same producer otherwise.
    assert_eq!(open.peer_names, vec!["producer-0.producers:9000"]);

    let moved = parsed(&[
        ("ROLE", "producer"),
        ("POD_NAME", "producer-0"),
        ("MINING_AUTH", MINING_AUTH),
        ("MINING_PORT", "9600"),
    ]);
    assert_eq!(
        moved.mining_rpc.unwrap().listen,
        "0.0.0.0:9600".parse().unwrap()
    );

    // No other node serves them to the cluster, whatever its environment holds: a node with a
    // data directory serves them on localhost alone, behind its cookie, and the simulator not
    // at all.
    for role in ["api", "sync"] {
        let node = parsed(&[("ROLE", role), ("MINING_AUTH", MINING_AUTH)]);
        let mining = node.mining_rpc.unwrap();
        assert_eq!(mining.listen, DEFAULT_MINING_LISTEN, "{role}");
        assert!(mining.salted_hashes.is_empty(), "{role}");
    }
    let tx_simulator = parsed(&[("ROLE", "tx-simulator"), ("MINING_AUTH", MINING_AUTH)]);
    assert!(tx_simulator.mining_rpc.is_none());
}

#[test]
fn a_miner_pod_is_no_node_and_mines_on_the_producer_of_its_ordinal_for_that_producer() {
    let env = [("ROLE", "miner")];
    // `spq-miner` takes its flags alone, with no command word before them.
    let words = miner_entrypoint(&env);
    assert!(words[0].starts_with("--"), "{words:?}");
    // None of these flags of a node: the miner's parser takes none of them and would refuse
    // the line. It takes `--metrics-listen`, checked below.
    for node_flag in ["--listen", "--network", "--data-dir", "--peer"] {
        assert!(!words.contains(&node_flag.to_string()), "{words:?}");
    }
    let first = parsed_miner(&env);
    assert_eq!(first.endpoint.host_and_port(), "producer-0.producers:9550");
    assert_eq!(first.endpoint.path(), "/");
    assert!(
        matches!(&first.credential, RpcMinerCredential::CookieFile(path)
            if path == &PathBuf::from("/mining/cookie")),
        "{:?}",
        first.credential
    );
    // The first producer's reward address: its blocks are that producer's own.
    assert_eq!(first.reward_address, reward_address(1));
    assert_eq!(first.num_threads.map(u16::from), Some(1));
    assert_eq!(first.status_interval, Duration::from_secs(30));
    assert_eq!(first.run_for, None);
    // Its metrics on the port every node's are on, or none with that port at 0.
    assert_eq!(first.metrics_listen, Some("0.0.0.0:9464".parse().unwrap()));
    let moved = parsed_miner(&[("ROLE", "miner"), ("METRICS_PORT", "9500")]);
    assert_eq!(moved.metrics_listen, Some("0.0.0.0:9500".parse().unwrap()));
    let without = parsed_miner(&[("ROLE", "miner"), ("METRICS_PORT", "0")]);
    assert_eq!(without.metrics_listen, None);

    // The replicas are spread over the three producers, and wrap around.
    for (pod, host_and_port, producer_id) in [
        ("miner-0", "producer-0.producers:9550", 1),
        ("miner-1", "producer-1.producers:9550", 2),
        ("miner-2", "producer-2.producers:9550", 3),
        ("miner-3", "producer-0.producers:9550", 1),
        ("miner-7", "producer-1.producers:9550", 2),
    ] {
        let mut env = env.to_vec();
        env.push(("POD_NAME", pod));
        let miner = parsed_miner(&env);
        assert_eq!(miner.endpoint.host_and_port(), host_and_port, "{pod}");
        assert_eq!(miner.reward_address, reward_address(producer_id), "{pod}");
    }

    let tuned = parsed_miner(&[
        ("ROLE", "miner"),
        ("POD_NAME", "miner-1"),
        ("REWARD_ADDRESS", OTHER_REWARD_ADDRESS),
        ("MINING_PORT", "9600"),
        ("MINING_COOKIE_FILE", "/run/secrets/miner"),
        ("MINER_THREADS", "4"),
        ("STATUS_SECS", "5"),
        ("PRODUCER_PREFIX", "node"),
        ("PEER_DOMAIN", "nodes"),
    ]);
    assert_eq!(tuned.endpoint.host_and_port(), "node-1.nodes:9600");
    assert_eq!(tuned.reward_address, reward_address(1000));
    assert!(
        matches!(&tuned.credential, RpcMinerCredential::CookieFile(path)
            if path == &PathBuf::from("/run/secrets/miner")),
        "{:?}",
        tuned.credential
    );
    assert_eq!(tuned.num_threads.map(u16::from), Some(4));
    assert_eq!(tuned.status_interval, Duration::from_secs(5));

    // With a pod name that gives no producer, it does not start.
    let unnumbered = entrypoint(&[("ROLE", "miner"), ("POD_NAME", "miner")]);
    assert!(unnumbered.unwrap_err().contains("does not end in a number"));
}

/// The mining port is named in the shared configuration and twice in the producers' manifest,
/// all equal to the entrypoint's default; the Secret's two keys are read where the runbook
/// says they are; and the miners are part of the devnet, one per producer.
#[test]
fn the_manifests_agree_on_the_mining_port_and_its_secret() {
    assert!(manifest("config.yaml").contains("\n  MINING_PORT: \"9550\"\n"));
    let producers = manifest("producers.yaml");
    assert!(producers.contains("    - name: mining\n      port: 9550\n"));
    assert!(producers.contains("            - name: mining\n              containerPort: 9550\n"));
    assert!(producers.contains(
        "            - name: MINING_AUTH\n              valueFrom:\n                \
         secretKeyRef:\n                  name: spq-mining\n                  key: auth\n"
    ));
    // Without the Secret a producer does not start: nobody could mine on it.
    assert!(!producers.contains("optional: true"));

    let miner = manifest("miner.yaml");
    // One miner per producer, each paid at its producer's address.
    assert!(manifest("config.yaml").contains("\n  PRODUCERS: \"3\"\n"));
    assert!(miner.contains("\n  replicas: 3\n"));
    assert!(!miner.contains("\n            - name: REWARD_ADDRESS\n"));
    // The cookie is mounted where the entrypoint looks for it by default.
    assert!(miner.contains("            - name: mining\n              mountPath: /mining\n"));
    assert!(miner.contains("            secretName: spq-mining\n"));
    assert!(miner.contains("              - key: cookie\n                path: cookie\n"));
    // The runbook makes the Secret with both keys.
    let readme = manifest("README.md");
    assert!(readme.contains("kubectl create secret generic spq-mining"));
    assert!(readme.contains("--from-file=\"$secret_dir/cookie\""));
    assert!(readme.contains("--from-file=\"$secret_dir/auth\""));
}

/// A network over several clusters (deploy/helm/starknet-l1): each producer's number is
/// given, not taken from its pod's ordinal, and its pod's name is not needed.
#[test]
fn a_producer_pod_given_its_number_takes_its_place_whatever_its_pod() {
    // Without PEERS it dials the producers before its number by name, as one of the
    // StatefulSet.
    for (number, num_before) in [("1", 0), ("2", 1), ("3", 2)] {
        let before: Vec<String> = (0..num_before)
            .map(|ordinal| format!("producer-{ordinal}.producers:9000"))
            .collect();
        let producer = parsed(&[
            ("ROLE", "producer"),
            ("POD_NAME", "producer-0"),
            ("PRODUCER_NUMBER", number),
        ]);
        assert_eq!(producer.peer_names, before, "{number}");
        let unnamed = parsed(&[("ROLE", "producer"), ("PRODUCER_NUMBER", number)]);
        assert_eq!(unnamed.peer_names, before, "{number}");
    }
    // Producer 1 keeps its signatures, whatever its pod's ordinal; the others drop them.
    for (number, replaces) in [("1", false), ("2", true), ("3", true)] {
        let producer = parsed(&[
            ("ROLE", "producer"),
            ("POD_NAME", "producer-0"),
            ("PRODUCER_NUMBER", number),
            ("REPLACE_SIGNATURES", "true"),
        ]);
        assert_eq!(producer.replace_proven_signatures, replaces, "{number}");
    }
}

#[test]
fn a_producer_number_outside_the_network_is_refused() {
    for number in [
        "0",
        "4",
        "-1",
        "abc",
        "1.5",
        "01",
        " 2",
        "99999999999999999999",
    ] {
        let refused = entrypoint(&[("ROLE", "producer"), ("PRODUCER_NUMBER", number)]);
        assert_eq!(
            refused.unwrap_err(),
            format!("PRODUCER_NUMBER must be one of the 3 producers, 1 to 3, got {number}\n"),
            "{number:?}"
        );
    }
    // A miner is refused the same, rather than mining on a producer that does not exist.
    let miner = entrypoint(&[("ROLE", "miner"), ("PRODUCER_NUMBER", "4")]);
    assert_eq!(
        miner.unwrap_err(),
        "PRODUCER_NUMBER must be one of the 3 producers, 1 to 3, got 4\n"
    );
}

/// PEERS names every node's peers, addresses or names, in place of the producers' names.
#[test]
fn every_node_dials_exactly_the_peers_given() {
    let peers = "203.0.113.11:9000 203.0.113.12:9000 producer-0.local-producers:9000";
    let addresses: Vec<SocketAddr> = vec![
        "203.0.113.11:9000".parse().unwrap(),
        "203.0.113.12:9000".parse().unwrap(),
    ];
    for node in [
        &[("ROLE", "producer"), ("PRODUCER_NUMBER", "2")][..],
        &[("ROLE", "producer"), ("POD_NAME", "producer-2")],
        &[("ROLE", "tx-simulator")],
        &[("ROLE", "api")],
        &[("ROLE", "sync")],
    ] {
        let mut env = node.to_vec();
        env.push(("PEERS", peers));
        let config = parsed(&env);
        assert_eq!(config.peers, addresses, "{node:?}");
        assert_eq!(
            config.peer_names,
            vec!["producer-0.local-producers:9000"],
            "{node:?}"
        );
    }
    // The prover is a node too; its line is `spq-prover prove`'s.
    let words = command_line(&[("ROLE", "prover"), ("PEERS", peers)]).unwrap();
    let dialed: Vec<&str> = words
        .windows(2)
        .filter(|pair| pair[0] == "--peer")
        .map(|pair| pair[1].as_str())
        .collect();
    assert_eq!(
        dialed,
        vec![
            "203.0.113.11:9000",
            "203.0.113.12:9000",
            "producer-0.local-producers:9000"
        ]
    );
    // A proving worker and a miner are no nodes: they dial no peer.
    for not_a_node in [
        &[("ROLE", "prover-worker")][..],
        &[("ROLE", "miner"), ("POD_NAME", "miner-0")],
    ] {
        let mut env = not_a_node.to_vec();
        env.push(("PEERS", peers));
        let words = command_line(&env).unwrap();
        assert!(!words.iter().any(|word| word == "--peer"), "{words:?}");
    }
    // Set to nothing, none: a producer alone in its network dials no name of a StatefulSet
    // it is not part of.
    for node in [
        &[("ROLE", "producer"), ("PRODUCER_NUMBER", "3")][..],
        &[("ROLE", "api")],
    ] {
        for nothing in ["", " "] {
            let mut env = node.to_vec();
            env.push(("PEERS", nothing));
            let alone = parsed(&env);
            assert!(
                alone.peers.is_empty() && alone.peer_names.is_empty(),
                "{env:?}"
            );
        }
    }
}

#[test]
fn a_peer_that_is_not_host_and_port_is_refused() {
    for peer in ["203.0.113.11", "host:", ":9000", "host:port", "a:1:2"] {
        let refused = entrypoint(&[("ROLE", "api"), ("PEERS", peer)]);
        assert_eq!(
            refused.unwrap_err(),
            format!("PEERS must be host:port or IPv4:port separated by spaces, got {peer}\n"),
            "{peer:?}"
        );
    }
    // A peer on a later line is dialed, and a bad one there is refused too.
    let config = parsed(&[
        ("ROLE", "api"),
        ("PEERS", "203.0.113.11:9000\n203.0.113.12:9000"),
    ]);
    assert_eq!(
        config.peers,
        vec![
            "203.0.113.11:9000".parse::<SocketAddr>().unwrap(),
            "203.0.113.12:9000".parse().unwrap(),
        ]
    );
    let refused = entrypoint(&[("ROLE", "api"), ("PEERS", "203.0.113.11:9000\nhost:")]);
    assert_eq!(
        refused.unwrap_err(),
        "PEERS must be host:port or IPv4:port separated by spaces, got host:\n"
    );
}

/// A miner given its producer's number and URL mines there and pays that producer, whatever
/// its pod is called: a Deployment's pod name has no ordinal.
#[test]
fn a_miner_pod_given_its_producer_and_url_mines_there_for_that_producer() {
    let miner = parsed_miner(&[
        ("ROLE", "miner"),
        ("POD_NAME", "miner-5d8f9c7b6-x2x9q"),
        ("PRODUCER_NUMBER", "2"),
        (
            "MINING_RPC_URL",
            "http://spq-producer-mining.devnet.svc:9550/",
        ),
    ]);
    assert_eq!(
        miner.endpoint.host_and_port(),
        "spq-producer-mining.devnet.svc:9550"
    );
    assert_eq!(miner.endpoint.path(), "/");
    assert_eq!(miner.reward_address, reward_address(2));
    // The number alone: that producer's name.
    let named = parsed_miner(&[("ROLE", "miner"), ("PRODUCER_NUMBER", "3")]);
    assert_eq!(named.endpoint.host_and_port(), "producer-2.producers:9550");
    assert_eq!(named.reward_address, reward_address(3));
    // The URL alone: the producer of its ordinal still chooses the reward address.
    let url_alone = parsed_miner(&[
        ("ROLE", "miner"),
        ("POD_NAME", "miner-1"),
        ("MINING_RPC_URL", "http://elsewhere:9600/"),
    ]);
    assert_eq!(url_alone.endpoint.host_and_port(), "elsewhere:9600");
    assert_eq!(url_alone.reward_address, reward_address(2));
    // A given reward address wins over both.
    let paid = parsed_miner(&[
        ("ROLE", "miner"),
        ("PRODUCER_NUMBER", "3"),
        ("REWARD_ADDRESS", OTHER_REWARD_ADDRESS),
    ]);
    assert_eq!(paid.reward_address, reward_address(1000));
}
