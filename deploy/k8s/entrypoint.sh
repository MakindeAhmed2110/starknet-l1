#!/usr/bin/env bash
# Starts one process of a Starknet L1 devnet in a pod, by ROLE: a block producer, a node that
# serves the API or a node that only syncs (`spq-devnet`, in the node image), a miner on a
# producer's mining calls (`spq-miner`) or the transaction simulator (`spq-tx-simulator`), both
# in the devnet-tools image, or
# the prover or one of its proving
# workers (`spq-prover`, in the prover image, prover/Dockerfile).
#
# Producers are the pods of one StatefulSet, so producer <i> is reachable by the others at
# <PRODUCER_PREFIX>-<i>.<PEER_DOMAIN>:<PORT>, whatever its address is after a restart. Producer
# <i> dials the producers before it; the transaction simulator, an API node, a syncing node
# and the prover dial all of them. A proving worker has no node: it dials the prover's port
# for workers, <PROVER_PREFIX>-0.<PROVER_DOMAIN>:<PROVER_WORKERS_PORT>. A miner has no node
# either: miner <i> calls producer <i modulo PRODUCERS> at its MINING_PORT.
#
# A network spread over several clusters has no one StatefulSet to name its producers by: each
# cluster runs one producer, numbered by PRODUCER_NUMBER, whose peers in the other clusters are
# addresses, given in PEERS, and whose miner is given its producer's URL in MINING_RPC_URL
# (deploy/helm/starknet-l1). Unset, the names above are used.
#
# Environment:
#   ROLE              producer | miner | tx-simulator | api | sync | prover | prover-worker
#   POD_NAME          (producer, miner, tx-simulator) the pod's name; its ordinal + 1 is the producer's
#                     number, and a miner takes the producer of its ordinal modulo PRODUCERS.
#                     A miner without it is miner-0. The simulator uses the unchanged pod
#                     ordinal as the low 16 bits of its ID.
#   PRODUCER_NUMBER   (producer, miner, tx-simulator) the producer's number, 1 to PRODUCERS, in place of the
#                     one POD_NAME gives: the producer dials the ones before it, and a miner
#                     mines on it and pays its reward address by default. Producer 1 keeps its signatures.
#                     A simulator uses the cluster number as the high 16 bits of its ID.
#   PEERS             (every node) the peers to dial, space-separated host:port or IPv4:port, in
#                     place of the producers' names. Set but empty: none. Unset: the names
#   MINING_RPC_URL    (miner) the URL of the mining calls, in place of the one of the producer's
#                     name, http://<host>:<port>/
#   PRODUCERS         number of producers in the network
#   NETWORK, SCHEME   the network's id and signature schemes (names separated by commas), the
#                     same in every process
#   BLOCK_INTERVAL_SECS  the block interval the network holds (default 20), the same in every
#                     process: the difficulty is adjusted to it
#   DIFFICULTY        expected hashes per block at the start (default: the binary's), the
#                     same in every process; the adjustment corrects it
#   MIN_PRICE         minimum bid in base units per gas (default: the binary's)
#   MAX_PRICE         maximum transfer and policy bid (default: the binary's)
#   PRODUCER_PREFIX   the producers' StatefulSet name (default producer)
#   PEER_DOMAIN       the producers' headless Service (default producers)
#   PORT              the port every node listens on (default 9000)
#   DATA_DIR          where the chain and the state are kept (default /data)
#   STATUS_SECS       seconds between status lines (default 30)
#   METRICS_PORT      the port that answers GET /metrics for Prometheus (default 9464); 0 for
#                     no metrics endpoint
#   MINING_PORT       (producer, miner) the port a producer serves the mining calls on to the
#                     cluster (default 9550), only with MINING_AUTH
#   MINING_AUTH       (producer) who may call the mining port: `user:salt$hash`, a user and a
#                     salted hash of its password (`--mining-auth`). Unset: a node serves the
#                     mining calls on 127.0.0.1:9550 alone, behind the cookie in its data
#                     directory
#   MINING_COOKIE_FILE
#                     (miner) the file with the miner's credential, one line of
#                     `user:password` (default /mining/cookie)
#   REWARD_ADDRESS    (miner) the address the miner's blocks pay, 64 hex digits (default:
#                     the reward address of producer PRODUCER_NUMBER, or else of its pod's
#                     ordinal modulo PRODUCERS + 1, whatever MINING_RPC_URL names)
#   MINER_THREADS     (miner) hashing threads (default 1)
#   TXS_PER_BLOCK     (tx-simulator) payments per block interval (default 5) only when
#                     SIMULATOR_SETTINGS is unset
#   SPLIT_ACCOUNTS    (tx-simulator) true: each account's payments go to one producer
#                     (default true)
#   SIMULATOR_SETTINGS (tx-simulator) path of the live load file
#   API_PORT          (api) the port that serves the JSON-RPC API, POST /v0 and /v0/submit, and GET /health
#                     (default 9545)
#   PROOFS            (every role but miner) the proof format: standard (the default),
#                     insecure-test (no security at all, for trying the prover on small
#                     machines) or none (a node that verifies no proof and asks for none; not
#                     for the prover or its workers). Every node of a network must agree
#   REPLACE_SIGNATURES
#                     (producer, tx-simulator, api, sync) true: the node drops the signatures its
#                     proven chain covers (`--replace-signatures`; default false). Producer 1
#                     keeps them, for a node that syncs by signatures. Ignored with
#                     PROOFS=none, where no node holds a proof to replace them by
#   PROVER_WORKERS_PORT
#                     (prover, prover-worker) the prover's port that its proving workers
#                     connect to (default 9100)
#   RANGE_SIGNATURES, RANGE_BLOCKS, RANGE_DEPTH, RANGES_IN_FLIGHT, REORG_DEPTH
#                     (prover) `spq-prover prove`'s --range-signatures, --range-blocks,
#                     --range-depth, --ranges-in-flight and --reorg-depth (default: the
#                     binary's)
#   PROVER_PREFIX     (prover-worker) the prover's StatefulSet name (default prover)
#   PROVER_DOMAIN     (prover-worker) the prover's headless Service (default provers)
#   SPQ_PRINT_COMMAND 1: print the command line and exit, to check a configuration
set -euo pipefail

role=${ROLE:?ROLE must be producer, miner, tx-simulator, api, sync, prover or prover-worker}
producers=${PRODUCERS:?PRODUCERS must be the number of producers}
network=${NETWORK:?NETWORK must be the network id}
scheme=${SCHEME:?SCHEME must be the signature schemes}
prefix=${PRODUCER_PREFIX:-producer}
domain=${PEER_DOMAIN:-producers}
port=${PORT:-9000}
mining_port=${MINING_PORT:-9550}

args=(--listen "0.0.0.0:$port" --network "$network" --scheme "$scheme"
    --block-interval-secs "${BLOCK_INTERVAL_SECS:-20}"
    --data-dir "${DATA_DIR:-/data}" --status-secs "${STATUS_SECS:-30}")
if [ -n "${DIFFICULTY:-}" ]; then
    args+=(--difficulty "$DIFFICULTY")
fi
if [ -n "${MIN_PRICE:-}" ]; then
    args+=(--min-price "$MIN_PRICE")
fi
if [ -n "${MAX_PRICE:-}" ]; then
    args+=(--max-price "$MAX_PRICE")
fi
metrics_port=${METRICS_PORT:-9464}
if [ "$metrics_port" != 0 ]; then
    args+=(--metrics-listen "0.0.0.0:$metrics_port")
fi

peer() {
    args+=(--peer "$prefix-$1.$domain:$port")
}

# The peers PEERS names, when it is set, even to none: each host:port or IPv4:port.
peers=()
peers_given=false
if [ -n "${PEERS+set}" ]; then
    peers_given=true
    # Every whitespace-separated word, newlines included.
    read -r -d '' -a peers <<<"$PEERS" || true
    for address in ${peers[@]+"${peers[@]}"}; do
        if ! [[ "$address" =~ ^[^:]+:[0-9]+$ ]]; then
            echo "PEERS must be host:port or IPv4:port separated by spaces, got $address" >&2
            exit 1
        fi
    done
fi

# A node's peers: those PEERS names, or else producers <first> to <last - 1> by name.
dial_peers() {
    if [ "$peers_given" = true ]; then
        for address in ${peers[@]+"${peers[@]}"}; do
            args+=(--peer "$address")
        done
    else
        for ((i = $1; i < $2; i++)); do
            peer "$i"
        done
    fi
}

# The producer's number PRODUCER_NUMBER gives, when it is set: 1 to PRODUCERS.
producer_number=
if [ -n "${PRODUCER_NUMBER:-}" ]; then
    if ! [[ "$PRODUCER_NUMBER" =~ ^[1-9][0-9]{0,8}$ ]] || [ "$PRODUCER_NUMBER" -gt "$producers" ]; then
        echo "PRODUCER_NUMBER must be one of the $producers producers, 1 to $producers, got $PRODUCER_NUMBER" >&2
        exit 1
    fi
    producer_number=$PRODUCER_NUMBER
fi

# The proof format, which every node of the network must agree on. A miner is no node.
proofs=${PROOFS:-standard}
case "$proofs" in
standard | insecure-test | none) ;;
*)
    echo "PROOFS must be standard, insecure-test or none, got $proofs" >&2
    exit 1
    ;;
esac
proof_format() {
    case "$proofs" in
    insecure-test) args+=(--insecure-test-proofs) ;;
    none) args+=(--no-proofs) ;;
    esac
}

# Whether a node drops the signatures its proven chain covers. Not the prover's, which takes
# no such flag. With PROOFS=none no node holds a proof, so there is nothing to
# replace, and the node would refuse the flag.
replace=${REPLACE_SIGNATURES:-false}
case "$replace" in
true | false) ;;
*)
    echo "REPLACE_SIGNATURES must be true or false, got $replace" >&2
    exit 1
    ;;
esac
replace_signatures() {
    if [ "$replace" = true ] && [ "$proofs" != none ]; then
        args+=(--replace-signatures)
    fi
}

# A flag of `spq-prover prove` from the variable of that name, when it is set.
prover_flag() {
    if [ -n "${!2:-}" ]; then
        args+=("$1" "${!2}")
    fi
}

# The prover and its workers make proofs, so they need a format.
needs_proofs() {
    if [ "$proofs" = none ]; then
        echo "PROOFS=none: a $role makes proofs, set PROOFS to standard or insecure-test" >&2
        exit 1
    fi
}

binary=spq-devnet

case "$role" in
producer)
    # Its number: PRODUCER_NUMBER, or else its pod's ordinal + 1.
    if [ -n "$producer_number" ]; then
        number=$producer_number
    else
        pod=${POD_NAME:?POD_NAME must be the pod name, or PRODUCER_NUMBER set}
        ordinal=${pod##*-}
        if ! [[ "$ordinal" =~ ^[0-9]+$ ]] || [ "$ordinal" -ge "$producers" ]; then
            echo "pod $pod is not one of the $producers producers $prefix-0..$prefix-$((producers - 1))" >&2
            exit 1
        fi
        number=$((ordinal + 1))
    fi
    command=run
    proof_format
    # Producer 1 keeps every signature: every other node dials it, and one that syncs the
    # proven blocks by their signatures finds them there.
    if [ "$number" -gt 1 ]; then
        replace_signatures
    fi
    # The mining calls, for the callers that hold the password MINING_AUTH is the hash of.
    if [ -n "${MINING_AUTH:-}" ]; then
        args+=(--mining-listen "0.0.0.0:$mining_port" --mining-auth "$MINING_AUTH")
    fi
    # The producers before it, by name, unless PEERS names its peers.
    dial_peers 0 "$((number - 1))"
    ;;
miner)
    # The producer it mines on: PRODUCER_NUMBER, or else the one of its pod's ordinal modulo
    # PRODUCERS.
    if [ -n "$producer_number" ]; then
        number=$producer_number
    else
        pod=${POD_NAME:-miner-0}
        ordinal=${pod##*-}
        if ! [[ "$ordinal" =~ ^[0-9]+$ ]]; then
            echo "pod $pod does not end in a number: its ordinal chooses the producer it mines on" >&2
            exit 1
        fi
        number=$((ordinal % producers + 1))
    fi
    binary=spq-miner
    command=
    # Not a node: none of the node's flags. It asks one producer for work and hands its
    # proofs in there, so the miners are spread over the producers. Its blocks pay the reward
    # address of the producer numbered PRODUCER_NUMBER, or else by its pod's ordinal (the
    # number in 64 hex digits), unless told another, whatever URL MINING_RPC_URL names.
    args=(--mining-rpc "${MINING_RPC_URL:-http://$prefix-$((number - 1)).$domain:$mining_port/}"
        --mining-cookie-file "${MINING_COOKIE_FILE:-/mining/cookie}"
        --reward-address "${REWARD_ADDRESS:-$(printf '%064x' "$number")}"
        --threads "${MINER_THREADS:-1}" --status-secs "${STATUS_SECS:-30}")
    # Its hashes, proofs and failed polls, on the same port as a node's metrics.
    if [ "$metrics_port" != 0 ]; then
        args+=(--metrics-listen "0.0.0.0:$metrics_port")
    fi
    ;;
tx-simulator)
    # A node, with the node's flags, of its own binary, which takes no command word.
    binary=spq-tx-simulator
    command=
    proof_format
    replace_signatures
    if [ "${SPLIT_ACCOUNTS:-true}" = true ]; then
        args+=(--split-accounts)
    fi
    # Each cluster and StatefulSet ordinal owns a disjoint group of keys.
    cluster=${PRODUCER_NUMBER:-1}
    pod=${POD_NAME:-tx-simulator-0}
    ordinal=${pod##*-}
    if ! [[ "$cluster" =~ ^[1-9][0-9]{0,4}$ && "$ordinal" =~ ^(0|[1-9][0-9]{0,4})$ ]] \
        || (( cluster > 65535 || ordinal > 65535 )); then
        echo "invalid simulator cluster or pod ordinal" >&2
        exit 1
    fi
    args+=(--simulator-id "$((cluster << 16 | ordinal))")
    if [ -n "${SIMULATOR_SETTINGS:-}" ]; then
        args+=(--simulator-settings "$SIMULATOR_SETTINGS")
    elif [ -n "${TXS_PER_BLOCK:-}" ]; then
        args+=(--txs-per-block "$TXS_PER_BLOCK")
    fi
    dial_peers 0 "$producers"
    ;;
api)
    # A node no miner calls: it follows the chain, answers the API from it and relays the
    # transactions it is sent to the producers.
    command=run
    proof_format
    replace_signatures
    args+=(--api-listen "0.0.0.0:${API_PORT:-9545}")
    dial_peers 0 "$producers"
    ;;
sync)
    # A node no miner calls and that serves nothing: it syncs from its volume on, from proofs
    # where its peers hold them, and follows the chain.
    command=run
    proof_format
    replace_signatures
    dial_peers 0 "$producers"
    ;;
prover)
    needs_proofs
    binary=spq-prover
    command=prove
    proof_format
    args+=(--workers-listen "0.0.0.0:${PROVER_WORKERS_PORT:-9100}")
    prover_flag --range-signatures RANGE_SIGNATURES
    prover_flag --range-blocks RANGE_BLOCKS
    prover_flag --range-depth RANGE_DEPTH
    prover_flag --ranges-in-flight RANGES_IN_FLIGHT
    prover_flag --reorg-depth REORG_DEPTH
    dial_peers 0 "$producers"
    ;;
prover-worker)
    needs_proofs
    binary=spq-prover
    command=work
    # A worker is not a node: none of the node's flags.
    args=(--prover "${PROVER_PREFIX:-prover}-0.${PROVER_DOMAIN:-provers}:${PROVER_WORKERS_PORT:-9100}")
    proof_format
    ;;
*)
    echo "ROLE must be producer, miner, tx-simulator, api, sync, prover or prover-worker, got $role" >&2
    exit 1
    ;;
esac

if [ "${SPQ_PRINT_COMMAND:-}" = 1 ]; then
    echo "$binary" ${command:+"$command"} "${args[@]}"
    exit 0
fi
# exec: the process must receive the pod's SIGTERM itself to stop cleanly. The miner and the
# transaction simulator have no command word: `spq-miner` and `spq-tx-simulator` take their
# flags alone.
exec "$binary" ${command:+"$command"} "${args[@]}"
