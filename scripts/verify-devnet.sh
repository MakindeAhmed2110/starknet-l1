#!/usr/bin/env bash
# Smoke test of the real binary, for a developer or an agent before a commit. Not run by CI:
# the flows it covers have tests of their own in crates/starknet-pq-devnet/tests, all but the
# canceled and overdrawn payments, which wait ten block intervals, too long for a test CI runs.
#
# Starts two block producers, a miner on the first one's mining calls and a wallet on localhost,
# in memory, and checks from the nodes' metrics endpoints and the miner's status lines that the
# chain grows, the miner's proofs made its blocks and they pay its producer, the
# wallet's payments are included, its delayed ones released, and those it cancels or overdraws
# dropped, both producers are on the same tip, and no process judged a signature or a block
# invalid; and from the second producer's JSON-RPC API that it answers its health check and names
# a tip at that height, and that the account the wallet has its guardian recover has the
# recovery key alone in force and paid after it. Prints one line per step, so a failure names the
# step that failed, and then the last lines of every log.
# A process of this run that exits fails the run at once, so the figures read always come
# from the processes started here, never from an earlier run still holding the ports.
#
#   scripts/verify-devnet.sh
#
# Environment: BASE_PORT (default 19000; the script uses BASE_PORT to BASE_PORT+199),
# STEP_TIMEOUT_SECS (how long each step may take, default 60).
set -euo pipefail

base_port=${BASE_PORT:-19000}
step_timeout_secs=${STEP_TIMEOUT_SECS:-60}
target_height=10
target_confirmed_payments=5
# Every wait in this script is bounded by a step timeout, so the processes need no longer.
run_secs=$((step_timeout_secs * 6))

cd "$(dirname "$0")/.."
# Cargo says where it put the binary: the target directory and a build target (CARGO_TARGET_DIR,
# CARGO_BUILD_TARGET or a config file) both move it. Compiler messages still go to the terminal.
node_bin=$(cargo build --release -p starknet-pq-devnet --message-format=json-render-diagnostics \
    | sed -n 's/.*"executable":"\([^"]*spq-devnet\)".*/\1/p' | tail -n 1)
if [ ! -x "$node_bin" ]; then
    echo "FAIL  the build reported no spq-devnet binary (got '$node_bin')"
    exit 1
fi
log_dir=$(mktemp -d)

pids=()
cleanup() {
    kill "${pids[@]}" 2>/dev/null || true
}
trap cleanup EXIT
# An interrupt stops the script; the EXIT trap then stops the processes.
trap 'exit 130' INT
trap 'exit 143' TERM

# Blocks about every second on a development machine, where the miner's one thread computes
# about 9 million hashes a second; the difficulty adjustment is off so the pace does not change
# during the run.
common=(--network 4242 --difficulty 9000000 --fixed-difficulty --block-interval-secs 1
    --funded-accounts 16 --status-secs 2 --run-secs "$run_secs")
names=(producer-0 producer-1 wallet miner)
metrics_ports=("$((base_port + 100))" "$((base_port + 101))" "$((base_port + 199))")
api_port=$((base_port + 150))
mining_port=$((base_port + 140))
cookie_file=$log_dir/producer-0.cookie
# The processes with a metrics endpoint are the first of `names`: all but the miner, which is
# no node and whose figures are read from the status lines it prints.
num_with_metrics=3

"$node_bin" run --listen "127.0.0.1:$base_port" --producer 1 \
    --mining-listen "127.0.0.1:$mining_port" --mining-cookie-file "$cookie_file" \
    --metrics-listen "127.0.0.1:${metrics_ports[0]}" "${common[@]}" \
    >"$log_dir/producer-0.log" 2>&1 &
pids+=($!)
"$node_bin" run --listen "127.0.0.1:$((base_port + 1))" --producer 2 \
    --peer "127.0.0.1:$base_port" --api-listen "127.0.0.1:$api_port" \
    --metrics-listen "127.0.0.1:${metrics_ports[1]}" "${common[@]}" \
    >"$log_dir/producer-1.log" 2>&1 &
pids+=($!)
"$node_bin" wallet --listen "127.0.0.1:$((base_port + 99))" --peer "127.0.0.1:$base_port" \
    --txs-per-block 4 \
    --metrics-listen "127.0.0.1:${metrics_ports[2]}" "${common[@]}" \
    >"$log_dir/wallet.log" 2>&1 &
pids+=($!)
# The miner reads the cookie once, when it starts: wait for the producer to write it.
cookie_deadline=$((SECONDS + step_timeout_secs))
until [ -s "$cookie_file" ]; do
    if ! kill -0 "${pids[0]}" 2>/dev/null || [ "$SECONDS" -ge "$cookie_deadline" ]; then
        echo "FAIL  the first producer writes its mining cookie (no file at $cookie_file)"
        echo "--- last lines of producer-0.log"
        tail -n 15 "$log_dir/producer-0.log" || true
        echo "logs kept in $log_dir"
        exit 1
    fi
    sleep 1
done
# One thread. Its blocks pay the reward address of the producer it mines on, number 1.
"$node_bin" miner --mining-rpc "http://127.0.0.1:$mining_port/" \
    --mining-cookie-file "$cookie_file" --reward-address "$(printf '%064x' 1)" \
    --threads 1 --status-secs 2 --run-secs "$run_secs" \
    >"$log_dir/miner.log" 2>&1 &
pids+=($!)

# metric <process index> <metric name, with labels if it has any>: the sample's value, or
# nothing when the endpoint does not answer or has no such sample.
metric() {
    curl --silent --max-time 2 --noproxy '*' "http://127.0.0.1:${metrics_ports[$1]}/metrics" \
        | awk -v name="$2" '$1 == name { print $2; exit }' || true
}

fail() {
    echo "FAIL  $1"
    for name in "${names[@]}"; do
        echo "--- last lines of $name.log"
        tail -n 15 "$log_dir/$name.log" || true
    done
    echo "logs kept in $log_dir"
    exit 1
}

# Fails the run if a process this script started is no longer running.
require_all_running() {
    local index
    for index in 0 1 2 3; do
        if ! kill -0 "${pids[$index]}" 2>/dev/null; then
            fail "$1 (${names[$index]} exited)"
        fi
    done
}

# step <description> <function>: polls the function until it succeeds or the step times out.
# The function leaves what it last saw in `seen`, which the failure line reports.
step() {
    local description=$1 check=$2 deadline=$((SECONDS + step_timeout_secs))
    seen=""
    while :; do
        require_all_running "$description"
        if "$check"; then
            break
        fi
        if [ "$SECONDS" -ge "$deadline" ]; then
            fail "$description (after ${step_timeout_secs}s: $seen)"
        fi
        sleep 1
    done
    # The figures count only if the processes that gave them are this run's.
    require_all_running "$description"
    echo "ok    $description ($seen)"
}

all_answer() {
    seen=""
    local index height answered=0
    for ((index = 0; index < num_with_metrics; index++)); do
        height=$(metric "$index" spq_chain_height)
        seen+="${names[$index]}=${height:-no answer} "
        [ -n "$height" ] && answered=$((answered + 1))
    done
    [ "$answered" -eq "$num_with_metrics" ]
}

chain_grows() {
    seen=""
    local index height reached=0
    for ((index = 0; index < num_with_metrics; index++)); do
        height=$(metric "$index" spq_chain_height)
        seen+="${names[$index]} height=${height:-?} "
        [ "${height:-0}" -ge "$target_height" ] && reached=$((reached + 1))
    done
    [ "$reached" -eq "$num_with_metrics" ]
}

# The miner on the mining calls, by the last status line it printed:
# `miner: hashes H | proofs accepted A refused R failed F | polls failed P`. Every block
# needed one of its proofs, and none was refused; the blocks pay the first producer's reward
# address, which the miner named, so that producer counts them as its own.
miner_proofs_accepted() {
    local status accepted refused own_blocks
    status=$(grep '^miner: hashes ' "$log_dir/miner.log" | tail -n 1 || true)
    accepted=$(printf '%s' "$status" | sed -n 's/.* proofs accepted \([0-9][0-9]*\) .*/\1/p')
    refused=$(printf '%s' "$status" | sed -n 's/.* refused \([0-9][0-9]*\) .*/\1/p')
    own_blocks=$(metric 0 spq_chain_own_blocks)
    seen="${status:-no status line yet}, producer-0 own blocks=${own_blocks:-?}"
    [ "${accepted:-0}" -ge "$target_height" ] && [ "${refused:-1}" -eq 0 ] \
        && [ "${own_blocks:-0}" -ge "$target_height" ]
}

payments_included() {
    local confirmed sent
    confirmed=$(metric 2 spq_wallet_txs_confirmed)
    sent=$(metric 2 spq_wallet_txs_sent_total)
    seen="wallet sent=${sent:-?} confirmed=${confirmed:-?}"
    [ "${confirmed:-0}" -ge "$target_confirmed_payments" ]
}

# Every other funded account's payments wait 2 seconds: the wallet saw one released, and the
# release phase of both producers released at least one.
delayed_payments_released() {
    local wallet released_0 released_1
    wallet=$(metric 2 spq_wallet_transfers_released)
    released_0=$(metric 0 'spq_releases_total{effect="released"}')
    released_1=$(metric 1 'spq_releases_total{effect="released"}')
    seen="released: wallet ${wallet:-?}, producer-0 ${released_0:-?}, producer-1 ${released_1:-?}"
    [ "${wallet:-0}" -ge 1 ] && [ "${released_0:-0}" -ge 1 ] && [ "${released_1:-0}" -ge 1 ]
}

# One funded account has recovery on: at the nonce after its declaration the wallet sends a
# recovery its guardian signs alone, which makes the account's recovery key its one key two
# seconds after its block, and then pays from it with that key. The wallet logs the account's
# address, the key's hash and the recovery's nonce when it starts. The second producer's API
# shows the key alone in force, put there by the last change, which the guardian signed alone
# and is due, and a nonce two past the recovery's: a payment was included after it, which only
# the recovery key could sign once the change was due, and none could while it was not.
recovery_line=""
account_recovered() {
    local address key_hash recovery_nonce account nonce in_force signer_set due
    [ -n "$recovery_line" ] \
        || recovery_line=$(grep 'the wallet recovers this account' "$log_dir/wallet.log" || true)
    address=$(printf '%s' "$recovery_line" | sed -n 's/.* address=\([0-9a-f]*\).*/\1/p')
    key_hash=$(printf '%s' "$recovery_line" | sed -n 's/.* recovery_key_hash=\([0-9a-f]*\).*/\1/p')
    recovery_nonce=$(printf '%s' "$recovery_line" | sed -n 's/.* nonce=\([0-9][0-9]*\).*/\1/p')
    if [ -z "$address" ] || [ -z "$key_hash" ] || [ -z "$recovery_nonce" ]; then
        seen="the wallet logged no account it recovers"
        return 1
    fi
    account=$(curl --silent --max-time 2 --noproxy '*' --header 'Content-Type: application/json' \
        --data "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"spq_getAccount\",\"params\":{\"address\":\"0x$address\"}}" \
        "http://127.0.0.1:$api_port/v0" || true)
    nonce=$(printf '%s' "$account" | grep -o '"nonce":[0-9]*' | head -n 1 | cut -d: -f2 || true)
    in_force=$(printf '%s' "$account" | sed -n 's/.*"in_force":{"key_hashes":\[\([^]]*\)\].*/\1/p')
    signer_set=$(printf '%s' "$account" | sed -n 's/.*"signer_set":"\([a-z]*\)".*/\1/p')
    due=$(printf '%s' "$account" | sed -n 's/.*"due":\([a-z]*\).*/\1/p')
    seen="account 0x$address, recovery key 0x$key_hash at nonce $recovery_nonce: nonce=${nonce:-?}"
    seen+=" keys in force=${in_force:-?} last change signed by ${signer_set:-none} due=${due:-?}"
    [ "$in_force" = "\"0x$key_hash\"" ] && [ "$signer_set" = guardian ] && [ "$due" = true ] \
        && [ "${nonce:-0}" -ge $((recovery_nonce + 2)) ]
}

# Every fourth funded account's payments wait ten block intervals, and the wallet follows each
# with a config change that changes nothing, which cancels it: the wallet saw one dropped, and the
# release phase of both producers dropped at least one as canceled.
delayed_payments_canceled() {
    local wallet canceled_0 canceled_1
    wallet=$(metric 2 spq_wallet_transfers_dropped)
    canceled_0=$(metric 0 'spq_releases_total{effect="dropped_canceled"}')
    canceled_1=$(metric 1 'spq_releases_total{effect="dropped_canceled"}')
    seen="dropped: wallet ${wallet:-?}; dropped as canceled: producer-0 ${canceled_0:-?}, producer-1 ${canceled_1:-?}"
    [ "${wallet:-0}" -ge 1 ] && [ "${canceled_0:-0}" -ge 1 ] && [ "${canceled_1:-0}" -ge 1 ]
}

# The same accounts then send a payment and, while it waits, an overdraft that spends its amount:
# the release phase of both producers pays the payment and drops the overdraft for funds.
delayed_payments_overdrawn() {
    local wallet short_0 short_1
    wallet=$(metric 2 spq_wallet_transfers_dropped)
    short_0=$(metric 0 'spq_releases_total{effect="dropped_insufficient_funds"}')
    short_1=$(metric 1 'spq_releases_total{effect="dropped_insufficient_funds"}')
    seen="dropped: wallet ${wallet:-?}; dropped for funds: producer-0 ${short_0:-?}, producer-1 ${short_1:-?}"
    [ "${short_0:-0}" -ge 1 ] && [ "${short_1:-0}" -ge 1 ]
}

# Two samples of one producer are not atomic, so the tip is read as (height, hash prefix) and
# compared only when both producers report the same height.
producers_agree() {
    local height_0 height_1 tip_0 tip_1
    height_0=$(metric 0 spq_chain_height)
    tip_0=$(metric 0 spq_chain_tip_hash_prefix)
    height_1=$(metric 1 spq_chain_height)
    tip_1=$(metric 1 spq_chain_tip_hash_prefix)
    seen="producer-0 height=${height_0:-?} tip=${tip_0:-?}, producer-1 height=${height_1:-?} tip=${tip_1:-?}"
    [ -n "$tip_0" ] && [ "$height_0" = "$height_1" ] && [ "$tip_0" = "$tip_1" ]
}

nothing_invalid() {
    seen=""
    local index name value total=0
    for ((index = 0; index < num_with_metrics; index++)); do
        for name in spq_signatures_invalid_total \
            'spq_blocks_invalid_total{validation="stateless"}' \
            'spq_blocks_invalid_total{validation="state"}'; do
            value=$(metric "$index" "$name")
            if [ -z "$value" ]; then
                seen="${names[$index]} did not report $name"
                return 1
            fi
            total=$((total + value))
        done
    done
    seen="invalid signatures and blocks on the $num_with_metrics processes with metrics: $total"
    [ "$total" -eq 0 ]
}

# The second producer's API: the health check passes, and spq_getTip names a tip at the target
# height or above.
api_answers() {
    local health tip height
    health=$(curl --silent --max-time 2 --noproxy '*' --output /dev/null \
        --write-out '%{http_code}' "http://127.0.0.1:$api_port/health" || true)
    tip=$(curl --silent --max-time 2 --noproxy '*' --header 'Content-Type: application/json' \
        --data '{"jsonrpc":"2.0","id":1,"method":"spq_getTip"}' \
        "http://127.0.0.1:$api_port/v0" || true)
    height=$(printf '%s' "$tip" | sed -n 's/.*"height":\([0-9][0-9]*\).*/\1/p')
    seen="health check: HTTP ${health:-no answer}; spq_getTip: ${tip:-no answer}"
    [ "$health" = 200 ] && [ -n "$height" ] && [ "$height" -ge "$target_height" ]
}

step "every process answers on its metrics endpoint" all_answer
step "the chain reaches height $target_height on every process" chain_grows
step "the second producer's API passes its health check and names the tip" api_answers
step "the miner's proofs were accepted for the chain's blocks, which pay its producer" \
    miner_proofs_accepted
step "the wallet's payments are included in blocks" payments_included
step "the wallet's delayed payments are released on both producers" delayed_payments_released
step "the wallet's recovery is in force and the account pays with its recovery key" \
    account_recovered
step "the wallet's canceled payments are dropped on both producers" delayed_payments_canceled
step "the wallet's overdrafts are dropped for funds on both producers" delayed_payments_overdrawn
step "both producers are on the same tip" producers_agree
step "no signature or block was judged invalid" nothing_invalid

rm -rf "$log_dir"
echo "PASS"
