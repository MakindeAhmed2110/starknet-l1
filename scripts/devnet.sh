#!/usr/bin/env bash
# Runs a development network of block producers on localhost: N producers (default 3), MINERS
# miners that each dial every producer and seal their block candidates, a wallet that sends
# signed payments to the first WALLET_PEERS of the producers (the others learn the transactions
# from those), and after a minute a late joiner that only relays.
# Each producer logs to devnet-logs/producer-<i>.log, each miner to devnet-logs/miner-<i>.log,
# and the wallet to devnet-logs/wallet.log (status lines and logs together).
#
#   scripts/devnet.sh [N]
#
# Environment: BLOCK_INTERVAL_SECS (the block interval the difficulty is adjusted to, default
# 10), DIFFICULTY (expected hashes per block at the start, default 90000000 for one miner; the
# adjustment corrects it for more), MINERS (default 1; 0 makes no blocks), BASE_PORT (default
# 9000), RUN_SECS (0 = until this script is interrupted, default 0), LATE_JOINER_AFTER_SECS
# (default 60, 0 for none), TXS_PER_BLOCK (payments the wallet sends per block interval,
# default 5, 0 for no wallet), WALLET_PEERS (producers the wallet connects to, default 1), SPLIT_ACCOUNTS (1: the
# wallet announces each account's payments to one of its producers only, default 0), WALLET_ACCOUNTS (the
# wallet pays between the first that many funded accounts only and leaves the others to people; unset = all),
# API_PORT (the first producer serves the JSON-RPC API on 127.0.0.1:API_PORT; unset = no API), DATA_DIR (a directory
# where every process keeps its chain and state, in a subdirectory of its own, and continues
# from them on the next run; unset = in memory, every run starts from genesis), MINING_RPC (1:
# every producer serves the mining calls on 127.0.0.1:BASE_PORT+40+<i> and writes its cookie to
# devnet-logs/producer-<i>.cookie, and each miner is no node: miner <i> is given the port and
# the cookie of producer <i modulo N> and mines there on MINER_THREADS threads, default 1, for
# blocks that pay an address of its own; default 0, where a miner is a peer of every producer).
#
# Written for bash 3.2, the one macOS ships: no negative array indices, and arrays that may be
# empty are expanded as ${array[@]+"${array[@]}"}, which `set -u` allows.
set -euo pipefail

count=${1:-3}
difficulty=${DIFFICULTY:-90000000}
miner_count=${MINERS:-1}
base_port=${BASE_PORT:-9000}
run_secs=${RUN_SECS:-0}
late_joiner_after=${LATE_JOINER_AFTER_SECS:-60}
block_interval_secs=${BLOCK_INTERVAL_SECS:-10}
txs_per_block=${TXS_PER_BLOCK:-5}
data_dir=${DATA_DIR:-}
wallet_peer_count=${WALLET_PEERS:-1}
mining_rpc=${MINING_RPC:-0}
miner_threads=${MINER_THREADS:-1}
# How long a producer may take to write its cookie file.
cookie_wait_secs=30
# The mining ports are BASE_PORT+40 and up: the late joiner, on BASE_PORT+N, must stay below
# them, and they below the miners that are peers, from BASE_PORT+80.
if [ "$mining_rpc" = 1 ] && [ "$count" -gt 39 ]; then
    echo "MINING_RPC=1 takes 39 producers at most: their mining ports would reach others' ports" >&2
    exit 1
fi
if [ "$wallet_peer_count" -lt 1 ] || [ "$wallet_peer_count" -gt "$count" ]; then
    echo "WALLET_PEERS must be between 1 and $count" >&2
    exit 1
fi
network=1

cd "$(dirname "$0")/.."
cargo build --release -p starknet-pq-devnet
node_bin=target/release/spq-devnet
mkdir -p devnet-logs

pids=()
cleanup() {
    kill "${pids[@]}" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

start_node() {
    # start_node <index> <producer-id or 0> <extra args...>
    local index=$1 producer=$2
    shift 2
    local args=(run --listen "127.0.0.1:$((base_port + index))" --network "$network" \
        --difficulty "$difficulty" --block-interval-secs "$block_interval_secs" \
        --run-secs "$run_secs")
    if [ "$producer" -gt 0 ]; then
        args+=(--producer "$producer")
    fi
    if [ -n "$data_dir" ]; then
        args+=(--data-dir "$data_dir/producer-$index")
    fi
    if [ "$index" -eq 0 ] && [ -n "${API_PORT:-}" ]; then
        args+=(--api-listen "127.0.0.1:$API_PORT")
    fi
    if [ "$producer" -gt 0 ] && [ "$mining_rpc" = 1 ]; then
        # A cookie an earlier run left would be read before this run's replaces it.
        rm -f "devnet-logs/producer-$index.cookie"
        args+=(--mining-listen "127.0.0.1:$((base_port + 40 + index))" \
            --mining-cookie-file "devnet-logs/producer-$index.cookie")
    fi
    "$node_bin" "${args[@]}" "$@" >"devnet-logs/producer-$index.log" 2>&1 &
    pids+=($!)
    echo "producer-$index: pid $! on 127.0.0.1:$((base_port + index)) (producer $producer)"
}

for ((i = 0; i < count; i++)); do
    peers=()
    if [ "$i" -gt 0 ]; then
        peers+=(--peer "127.0.0.1:$base_port")
    fi
    if [ "$i" -gt 1 ]; then
        peers+=(--peer "127.0.0.1:$((base_port + i - 1))")
    fi
    start_node "$i" "$((i + 1))" ${peers[@]+"${peers[@]}"}
done

# wait_for_cookie <producer index>: until the producer wrote its cookie file, which a miner
# reads once when it starts. Fails if the producer exits or the wait passes cookie_wait_secs.
wait_for_cookie() {
    local index=$1 deadline=$((SECONDS + cookie_wait_secs))
    until [ -s "devnet-logs/producer-$index.cookie" ]; do
        if ! kill -0 "${pids[$index]}" 2>/dev/null; then
            echo "producer-$index exited before it wrote its cookie;" \
                "see devnet-logs/producer-$index.log" >&2
            exit 1
        fi
        if [ "$SECONDS" -ge "$deadline" ]; then
            echo "producer-$index wrote no cookie in ${cookie_wait_secs}s;" \
                "see devnet-logs/producer-$index.log" >&2
            exit 1
        fi
        sleep 1
    done
}

for ((i = 0; i < miner_count; i++)); do
    if [ "$mining_rpc" = 1 ]; then
        # No node: the miner asks one producer for work and hands its proofs in there.
        mined_producer=$((i % count))
        wait_for_cookie "$mined_producer"
        reward_address=$(printf '%064x' "$((1000 + i))")
        "$node_bin" miner --mining-rpc "http://127.0.0.1:$((base_port + 40 + mined_producer))/" \
            --mining-cookie-file "devnet-logs/producer-$mined_producer.cookie" \
            --reward-address "$reward_address" \
            --threads "$miner_threads" --run-secs "$run_secs" \
            >"devnet-logs/miner-$i.log" 2>&1 &
        pids+=($!)
        echo "miner-$i: pid $! on the mining calls of producer-$mined_producer," \
            "paid at address 0x$reward_address"
        continue
    fi
    miner_args=(miner --listen "127.0.0.1:$((base_port + 80 + i))" --network "$network" \
        --difficulty "$difficulty" --block-interval-secs "$block_interval_secs" \
        --run-secs "$run_secs" --seed "$((2026 + i))")
    # Candidates are not relayed: a miner dials every producer.
    for ((j = 0; j < count; j++)); do
        miner_args+=(--peer "127.0.0.1:$((base_port + j))")
    done
    if [ -n "$data_dir" ]; then
        miner_args+=(--data-dir "$data_dir/miner-$i")
    fi
    "$node_bin" "${miner_args[@]}" >"devnet-logs/miner-$i.log" 2>&1 &
    pids+=($!)
    echo "miner-$i: pid $! on 127.0.0.1:$((base_port + 80 + i)), sealing for $count producer(s)"
done

if [ "$txs_per_block" -gt 0 ]; then
    wallet_peers=()
    for ((i = 0; i < wallet_peer_count; i++)); do
        wallet_peers+=(--peer "127.0.0.1:$((base_port + i))")
    done
    if [ -n "$data_dir" ]; then
        wallet_peers+=(--data-dir "$data_dir/wallet")
    fi
    if [ "${SPLIT_ACCOUNTS:-0}" = 1 ]; then
        wallet_peers+=(--split-accounts)
    fi
    if [ -n "${WALLET_ACCOUNTS:-}" ]; then
        wallet_peers+=(--wallet-accounts "$WALLET_ACCOUNTS")
    fi
    "$node_bin" wallet --listen "127.0.0.1:$((base_port + 99))" --network "$network" \
        --difficulty "$difficulty" --block-interval-secs "$block_interval_secs" \
        --run-secs "$run_secs" --txs-per-block "$txs_per_block" \
        "${wallet_peers[@]}" >devnet-logs/wallet.log 2>&1 &
    pids+=($!)
    echo "wallet: pid $! on 127.0.0.1:$((base_port + 99)), $txs_per_block payments per block" \
        "to the first $wallet_peer_count producer(s)"
fi

if [ "$late_joiner_after" -gt 0 ]; then
    sleep "$late_joiner_after"
    start_node "$count" 0 --peer "127.0.0.1:$base_port"
fi

echo "logs in devnet-logs/; Ctrl-C stops every process"
wait
