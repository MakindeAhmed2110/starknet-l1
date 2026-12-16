# Running a development network

How to run a network of this repository's binaries on one machine, and how to read what its
processes print and export. The [README](../README.md) has the short version.

## A network on localhost

`scripts/devnet.sh 3` runs three block producers on localhost (the `spq-devnet` binary of
`crates/starknet-pq-devnet`: the real producer with a difficulty adjusted every 60 blocks to hold
a set block interval, `BLOCK_INTERVAL_SECS`, and a genesis state that funds a set of accounts), a
miner on each producer's mining calls (`spq-miner --mining-rpc`, a second binary of the same crate, below: it is given
candidates by its producer and does SHA-256d work on a simulated Bitcoin header for them; the
miners are the only processes that hash, and a network without one makes no blocks), a
transaction simulator (`spq-devnet tx-simulator`: a node that produces no blocks, holds the keys of
those accounts, sends signed payments to the producers and tracks the balances and nonces) and a
late joiner; logs go to `devnet-logs/`. With `DATA_DIR=<dir>` every node keeps its chain and state on disk (`--data-dir`, a redb database file) and continues from them on the next run. The node checks the storage
format and bound network parameters on open. Use a fresh data directory on each node
when starting a new chain or changing incompatible network settings.

To run a network on Kubernetes, one producer, miner or transaction simulator per pod, see
[`deploy/k8s`](../deploy/k8s/README.md).

## A miner on a producer's mining RPC

`spq-miner --mining-rpc URL --reward-address HEX` runs a miner that is no node: it calls
`createauxblock` at the mining RPC of one producer every second, hashes the work it is answered on
`--threads` threads (default: one per core of the machine), and hands in each proof with
`submitauxblock` (design section 6.8). Its blocks pay `--reward-address`. It authenticates with
`--mining-user` and `--mining-password`, or with a cookie file, one line of `user:password`
(`--mining-cookie-file`, read once when the miner starts), or not at all. A call that fails
is logged and the next one is made a second later; no proof is handed in twice.

It prints what it mines on, then a status line every `--status-secs`:
`miner: hashes … | proofs accepted … refused … failed … | polls failed …`. With
`--metrics-listen ADDR` it answers `GET /metrics` with the same figures ("Metrics", below). A
producer run with `--mining-listen` serves the two calls (below).

`scripts/devnet.sh 3` runs the network with such miners: every producer serves the mining calls
on a port of its own (`BASE_PORT+40+i`) and writes its cookie to
`devnet-logs/producer-<i>.cookie`, and miner `i` of `MINERS` (default: as many as producers) is
given the port and the cookie of producer `i` modulo the number of producers, hashes on
`MINER_THREADS` threads (default 1) and is paid at that producer's reward address, so that the
producer's status line and metrics count the blocks as its own. A producer nobody
mines on makes no block of its own and follows the others. A proof for a block another miner's
block came before is counted under `failed`. `scripts/verify-devnet.sh` is the
smoke test on the same setup, with one such miner on the first producer. On Kubernetes the
miners are `deploy/k8s/miner.yaml` ([`deploy/k8s`](../deploy/k8s/README.md), "The miner").

## Replacing signatures with proofs

With `--replace-signatures` a node with a proof verifier drops the 7.9 KB signature of each
transaction its proven chain covers and keeps the body and a record of a byte or two (design
section 8.7). It does so a range at a time, about 8,000 transactions a second, also for the blocks proven before
the flag was set, so it can be turned on by restarting a node with it. The newest blocks, which no
proof covers yet, keep their signatures.

Such a node cannot serve the signatures it dropped, so a node that syncs by signatures
needs a peer that kept them: leave the flag off on at least one producer. `spq-prover prove`
refuses it. The database file does not shrink; later rows reuse the space.

## The mining calls' port

With `--mining-listen ADDR` a `run` process serves the mining calls for pool software on `ADDR`
(design section 6.8): JSON-RPC at `POST /`, on a port of its own, behind HTTP basic
authentication. A caller presents one of:

- the cookie: the process writes `__cookie__:PASSWORD` to a file readable by its owner alone,
  with a password new at every start, and removes the file when it stops. Pool software on the
  same machine reads the file and presents the line as it is. The file is at
  `--mining-cookie-file PATH` when that is given, beside any other credential; otherwise it is
  `.cookie` in the data directory, and only when there is no other credential. The path is one
  process's own: two processes given the same path replace each other's cookie;
- a user with a salted hash of its password, `--mining-auth 'user:salt$hash'`, in the format of
  Bitcoin Core's `rpcauth` (its `share/rpcauth/rpcauth.py` writes the entry); the flag may be
  repeated;
- `--mining-user USER --mining-password PW`. The password is on the command line, where other
  users of the machine can read it, so prefer one of the two above.

A caller without a credential is answered 401, and one with a wrong one is answered 401 after
250 ms. `--mining-no-auth` serves every caller. A process with the port on, authentication on,
no credential, no cookie path and no data directory does not start. `spq-prover prove` passes
these flags on to its node, which then serves the port as well.

The port serves the two mining calls, in Namecoin's fields, byte orders and error codes, and beside them `help` and `getnetworkinfo`. A request is one
JSON object with `method`, positional `params` and `id`; its `jsonrpc` member may be `"2.0"`,
`"1.0"`, anything else or absent, and a batch is refused. The answer always has `result`, `error` and `id`.

- `createauxblock(address)`: a block candidate that pays `address`, written `0x` and 64
  lowercase hex digits. The result has `hash`, `chainid`, `previousblockhash`, `coinbasevalue`,
  `bits`, `height` and `target`, and `coinbasevaluebaseunits`, a field of this port's own. A
  hash is the hex of its bytes in reversed order and `target`
  the hex of the full target, least significant byte first, both without a prefix.
  `coinbasevalue` is what the candidate credits its address in units of 10^-8 STRK, rounded
  down, a whole number, which is the unit and the type pool software expects of the field;
  `coinbasevaluebaseunits` is the same credit exactly, in base units, as a string of decimal
  digits of any length. A STRK is 10^18 base units (`ledger_core::UNIT_DECIMALS`), and by that a devnet's `coinbasevalue`
  is 0: its block reward is 1,000,000 base units and its fees are of that order, far below
  one unit of 10^-8 STRK. Read the string for a devnet's amounts. With
  `--mining-target-name _target` the target is answered under the name `_target` in place of
  `target`: Namecoin Core answers that name and some pool software reads no other (Dogecoin
  Core answers `target` by default, as this port does). Errors: -5
  for a string that is no address, -10 when the node has no candidate (it is syncing, produces
  no blocks or has stopped producing), -32603 for a credit that `coinbasevalue` cannot say in 64 bits, which is
  a broken invariant: it takes about 1.8 x 10^11 STRK, and a network's parameters keep its
  supply below that.
- `submitauxblock(hash, auxpow)`: the proof of work for the candidate `hash`, as the hex of
  Namecoin's `CAuxPow` serialization, read as loosely as Namecoin reads it in two things:
  whatever the parent block hash is, and with the coinbase serialized with or without its
  witness. A coinbase index other than 0 is refused, as Dogecoin refuses it, and so is a
  part over its cap. The node stores and
  relays the proof in one encoding of that layout, with the hash of the parent header there
  and the coinbase without its witness. `true` when the block joins the chain, as the
  new tip; `false` when the proof fails its check, or passes and the block does not join the
  chain (the node logs why). A candidate extends the tip: once the tip changes its hash is unknown. Errors: -10 while
  the node is syncing, -8 for a hash that is not 64 hex digits or is of no candidate the node
  holds, -22 for a proof that is not hex, is longer than 32,768 bytes or does not decode.

- `help` or `help(command)`: the methods the port serves, as text, for pool software that asks
  a node which calls it has. Without a command (or with an empty one) the usage line of every
  method, one per line, under a `== Category ==` line as Bitcoin Core lists its own; with a
  method's name, its usage line, an empty line and a sentence on what it does; with any other
  name the text `help: unknown command: ` and the name, which is no error (Bitcoin Core's
  answer). Errors: -1 for more than one parameter, -3 for a parameter that is not a string.
- `getnetworkinfo`: the node's build and its connections, which pool software asks before it
  takes work and refuses a node with none. Six fields of Bitcoin Core's answer: `version`
  (the build's version as one number, `10000 * major + 100 * minor + patch`), `subversion`
  (`/starknet-pq-devnet:MAJOR.MINOR.PATCH/`, in the form of Bitcoin's user agent; a node sends
  it to no peer), `protocolversion` (the version of the peer protocol the node speaks),
  `connections` (the connections to peers that are open, one whose handshake is not done
  included, as Bitcoin Core counts its own), and `connections_in` and `connections_out`
  (those the peers opened and those the node opened, which add up to `connections`). The
  other fields of Bitcoin Core's answer are left out: the node has no value for them, and
  `localrelay` is not published. Errors: -1 for
  a call with a parameter, -32603 by a node that is stopping.

The two mining calls are answered -1 with their usage for another number of parameters, -3 for
a parameter that is not a string and -32603 by a node that is stopping; a method the port
does not serve is answered -32601. A request body over 256 KiB is answered 413, and a
connection beyond the 256 served at once 429, both without a body. A connection is closed without an answer when a request's head has not
come within 30 seconds of its opening or of the answer before, or the body within 30 seconds
of the head, so pool software that keeps a connection open and calls less often than that
connects again. The port speaks HTTP/1.1. An error's HTTP status is
Bitcoin Core's (404 for an unknown method, 400 for a batch or an object that is no call, 500 otherwise),
and 200 for the error of a call that says it is JSON-RPC 2.0, whose answer also has `"jsonrpc":"2.0"`.

```bash
curl --user "$(cat DATA_DIR/.cookie)" --data-binary \
  '{"id":1,"method":"createauxblock","params":["0x<64 hex digits>"]}' http://127.0.0.1:PORT/
```

## The JSON-RPC API

With `--api-listen ADDR` a process serves the node's API for wallets and explorers on `ADDR`
(`crates/starknet-pq-api`; its design is the "RPC API" part of the implementation design, which
is not published).
`API_PORT=9545 scripts/devnet.sh` gives it to the first producer. It is JSON-RPC 2.0 at
`POST /v0`, with parameters by name and batches of up to 50 calls. The default 1 MiB HTTP limit
covers the entire request, including a batch. Larger requests receive HTTP 413. Each hex
transaction must also fit the protocol byte limit or the call returns `-32602`.
`GET /health` answers 200
while no header sync or block download from a peer is under way and the tip is the best block
the node stores, and 503 otherwise, for a load balancer. Startup runs fork choice on the stored
blocks before serving requests, even without peers. A node alone at its best tip answers 200.
The running node reports `"status"` as `"ok"` or `"syncing"`, alongside
`"tip_height"` and `"peers"`. A node that is shutting down answers 503 with `{"status":"stopped"}`
alone. The API is not authenticated, and it answers a browser's CORS preflight for any
origin, so a web page can call it: give it a public address only behind a load balancer that
ends TLS and limits clients.

```
curl -s -H 'Content-Type: application/json' http://127.0.0.1:9545/v0 \
    -d '{"jsonrpc":"2.0","id":1,"method":"spq_getTip"}'
```

Hashes and addresses are `0x` and 64 lowercase hex digits, byte strings are `0x` and lowercase
hex, amounts and prices are decimal strings, and heights, times, nonces and gas are numbers.
`spq_getTip` answers the tip itself. `spq_getAccount` and `spq_getTransactionStatus` name the
tip they were made at, and take an optional `at`, a block hash: they fail with `TIP_MOVED` if
the tip is another block. `spq_getNetwork` and `spq_getBlock` name no tip and take no `at`.

| Method | Parameters | Result |
|---|---|---|
| `spq_getNetwork` | none | `api_version`, `network_id`, `genesis_hash`, `schemes` (enabled numeric wire IDs in increasing order, 1 for SHA2-128s, 2 for BLAKE2s-128s, 3 for BLAKE2s-128f, 4 for SHA2-128f), `tx_versions` (accepted transaction versions in strictly increasing order, currently `[1]`), `block_interval_secs`, `max_future_timestamp_secs`, `funded_accounts` (of all the schemes together; with `k` schemes, index `i` of the scheme at position `j` of `schemes` is funded when `i * k + j < funded_accounts`), `node_commit` (`null` unless the build was given `SPQ_NODE_COMMIT`), and `delay_params`, what the rules of delays, alerts and config changes read: `min_transfer_delay_seconds` (the shortest an account with a guardian may set), `max_transfer_delay_seconds`, `max_owner_delay_seconds`, `max_recovery_delay_seconds` (besides "never"), `alert_delays_seconds` (the delay of each level, level 1 first), `watchtowers` (the whitelist, in increasing order), `max_config_change_tip` and `max_alert_tip` (the most each names as its priority, per unit of gas, in base units), and `block_release_gas_limit` |
| `spq_getTip` | none | `hash`, `height`, `timestamp`, `next_base_price` |
| `spq_getAccount` | `address`, `at` | `tip`, `address`, `exists`, `balance`, `nonce`, `config` (always present, including for an unknown address, whose initial key hash is the address itself; its `timestamp`, the tip's, the time the node judges a submitted transaction at, and at that time: the `stored` config, the config `in_force`, each with `key_hashes`, `threshold`, `transfer_delay_seconds`, `owner_delay_seconds`, `recovery_delay_seconds` (`null` when the guardian alone changes nothing), `watchtowers` and `guardian` (`null` for an account without one); the `cancel_count`; the `pending_change`, the change it requested last or `null`, with the fields its `change` sets and no other (a `recovery_delay_seconds` or `guardian` of `null` there clears it), its `signer_set`, `requested_at`, `own_due_time`, `held_until` (while alerts of the watchtowers the `stored` config names hold it, before its own due time or after, when the last of them ends; else `null`) and whether it is `due`; and `transfers_blocked`, true while that change is not due), `alert` (`null` for an account that never raised one; else its last alert, active or expired: its `level`, `raised_at`, the timestamp of the block that first raised it, and `expires_at`, `raised_at` plus the level's step, the first block timestamp at which it is not active) |
| `spq_submitTransaction` | `transaction`: the canonical encoding, as hex | `hash`, and `status`: `pool`, `waiting` or `included` |
| `spq_getTransactionStatus` | `hash`, `at` | `tip` and `inclusion`. A transaction outside the current chain returns `inclusion: null` and no other fields besides `tip`. An inclusion gives `hash`, `height`, zero-based `position` and `depth`. The separate `delayed` field is null unless this transaction requested a delayed transfer. Otherwise it gives `release_time`, `outcome`, `reason` and `release_block` as described below. |
| `spq_getBlock` | `block_id`: a hash, a height on the current chain or `"latest"`; `bodies`; `releases`; `raw` | `hash`, `height`, `parent_hash`, `timestamp`, `gas_used`, `base_price`, `reward_address`, `tx_list_commitment`, `release_commitment` (the root over each final `tx_hash` and its accepted or rejected outcome in release order), `difficulty_target` (the header's target in Bitcoin's compact form, `bits`, as eight hex digits), `tx_hashes`, `tx_key_hashes` (in the same order, the hashes of the keys that signed the block's copy of each, as its transaction list names them: the `owner`'s, `null` for a recovery, which the guardian signs alone, and the `guardian`'s, `null` when the guardian did not sign), and with `bodies` the decoded `transactions` (each with its `hash` and its body's fields as the ledger writes them: its numeric `version`, `sender`, `nonce`, `price`, `priority`, `signer_set` (`owner`, `both` or `guardian`), and its `action`, an object of one field named for the action, which holds what that action carries: `transfers` holds the list of transfers, each a `recipient` and an `amount`; `change_definition` holds the fields the change sets and no other, as `spq_getAccount`'s `pending_change` gives them; `alert` holds a positive level from the network's table; and for a transfer in a block of the current chain its `effect` (`paid` or `delayed`, otherwise `null`). Read the current schedule from `spq_getTransactionStatus`. The entry also includes its `metadata`, 32 bytes as hex, or `null` for none), which is `null` if the node does not hold every body of the block; with `releases`, the `releases` array in commitment order, each entry containing only `tx_hash` and `outcome` (`accepted` for payment or `rejected` for cancellation or insufficient funds). A reschedule updates transaction status and adds no entry. The array is empty for genesis and `null` off the current chain. With `raw`, beside the decoded fields and with or without `bodies`, the canonical bytes as hex: `raw_header`, the header's encoding, whose hash under the tag `SNPQ/BLOCK/v0` is `hash`, and `raw_bodies`, each transaction body's encoding in block order, whose hash under the tag `SNPQ/TX/ACTION/v0` is the entry of `tx_hashes` at the same position (a body has no authorization, so it is not what `spq_submitTransaction` takes), which is `null` if the node does not hold every body of the block, and `raw_aux_pow`, the encoding of the block's AuxPoW, its proof of work, which commits to `hash` and meets the header's difficulty target, and is `null` for genesis, which has none; the whole result is `null` for a block the node does not store |

A transaction refusal carries a code, a symbolic message and any details in the table below.
An invalid transaction parameter, including malformed or oversized hex, gives `-32602`
(`Invalid params`). Valid hex that fails transaction decoding gives code 1. Neither
response carries `data`. Internal failures, including shutdowns and inconsistent node
state, give `-32603` (`Internal error`) without `data`. The node logs the cause. A wallet
should check for inclusion after a submission returns an internal error.

| Code | Name | `data` |
|---|---|---|
| 1 | `MALFORMED_TRANSACTION`: the bytes do not decode, or not canonically | |
| 2 | `INVALID_SIGNATURE` | |
| 3 | `NEVER_INCLUDABLE`: no block can include it | |
| 4 | `NONCE_EXPIRED`: the nonce is below the account's | `expected_nonce` |
| 5 | `NONCE_AHEAD`: the nonce is above the account's, which has one live transaction | `expected_nonce` |
| 7 | `BALANCE_NOT_COVERED`: the balance does not cover the most it can cost | |
| 8 | `POOL_FULL` | |
| 9 | `MARGIN_NOT_MET`: the account's pool transaction is not outbid in both price and priority | `pool_tx` |
| 10 | `WAITING_FULL` | |
| 11 | `RULE_NOT_MET`: a rule of execution without a code of its own refuses it at the tip, such as a key that is not the account's. One that reads the state may pass later; one that reads only the transaction and the network's parameters never does | `rule` |
| 14 | `ARITHMETIC_OVERFLOW` during transaction validation | |
| 15 | `EMPTY_TRANSFER_LIST` when a transfer names no recipient | |
| 16 | `ZERO_TRANSFER_AMOUNT` when any amount is zero | |
| 31 | `TRANSFER_BLOCKED`: the account's pending config change is not due (`spq_getAccount` says when it is) | |
| 32 | `CHANGE_WEAKER_THAN_PENDING`: a config change signed by a weaker signer set than the pending one, which is not due | `pending_signer_set` |
| 33 | `CHANGE_INSIDE_SPACING`: a config change of the pending one's signer set before the spacing after it ends | `spacing_end` (a timestamp, in seconds since the Unix epoch) |
| 34 | `SIGNER_SET_NOT_ALLOWED`: the body's signer set is not one its action may have on the account | `signer_set` |
| 35 | `PRIORITY_ABOVE_CAP`: a config change or an alert whose priority is above the network's cap for its kind | `priority`, `cap` (each per unit of gas, in base units) |
| 36 | `WATCHTOWER_NOT_ON_WHITELIST`: a config names it, or it sent an alert | `watchtower` |
| 37 | `CONFIG_NAMES_ITSELF`: a config names its own account as its guardian or a watchtower | |
| 38 | `ALERT_LEVEL_NAMES_NO_STEP`: an alert to a level that names no step of the network's table, such as level 0 | `level` |
| 39 | `ALERT_NOT_ABOVE_ACTIVE`: the alert's step is not above the sender's active alert's | `active_level` |
| 41 | `RECOVERY_OFF`: a recovery, a config change the guardian signs alone, on an account whose recovery delay is never | |
| 20 | `TIP_MOVED`: a read pinned with `at`, at another tip | `tip` |

The signature is checked once the bytes decode and before the node's own checks, so a
transaction with a bad signature and a spent nonce is `INVALID_SIGNATURE`. A price below the next base price can
leave the transaction in the pool. Submission reports placement at that moment. An absent
inclusion cannot tell a client whether the node still holds the transaction.

For delayed transfers, `release_time` is the last scheduled time in Unix seconds. While pending,
`outcome`, `reason` and `release_block` are null. After processing, `outcome` is `accepted`
for payment or `rejected` with reason `canceled` or `insufficient_funds`. Only a rejected
transfer has a non-null reason. The final `release_block` contains `hash`, `height` and
`depth`. Both depths count from the named block through the same tip, inclusive.

To reconstruct `release_commitment`, use the ordered `releases` array. Each leaf payload
is the original 32-byte `tx_hash` followed by one byte, `0x00` for `accepted` or `0x01`
for `rejected`. Both rejection reasons have the same tag. Use the transaction tree shape
with the `SNPQ/RELEASE-LIST/{LEAF,NODE,EMPTY}/v0` tags. With no final outcome, including
a block that only reschedules payments, the root is the empty-list hash.

The local `block_releases` row keeps every examined hash and its effect so a disconnect
can undo status changes. Each entry takes 33 bytes, or 41 with a rescheduled deadline.
The queue holds the sender and cancel count while a transfer waits. The
`transfer_status` request uses nine bytes for the tag and initial deadline.
A config change prevents payment immediately. The delayed outcome stays
`null` until a release block records the cancellation. Then `outcome` is
`rejected`, `reason` is `canceled` and `release_block` identifies that block.

**Use fresh data directories on all nodes.** The unreleased storage format stays at
version 1. An older database can pass the startup check and then fail when
reading release or status entries or disconnecting a block. Start with a fresh
development chain for this layout.

Every devnet has the same delays: a shortest transfer delay of 3 minutes for an account with a
guardian, a longest of 2 days, deadlines in exact seconds, alert steps of 5, 10 and 20
minutes, and 365 days for the longest owner delay and the longest recovery delay. The shortest
delay is above the 60 seconds a block may be stamped ahead, so a producer cannot skip it.

Genesis funds each account at the hash of its original public key. An address with no stored
config has that one key, threshold 1, no delays, no guardian or watchtowers, and recovery off.
The node accepts transaction version 1, speaks peer protocol 1 and uses storage
format 1. Run matching builds of the nodes and wallets.

Even-indexed accounts pay immediately. At nonce 0 the owner of each odd-indexed account
installs account 0 as guardian and sets the delays. The initial owner delay is zero, so the
policy applies by the next block. Account 0 can co-sign without sending a transaction first.
Both keys sign each payment. The transfer waits at least 3 minutes and the first block at or
after its due time releases it unless it was canceled or lacks funds.

Account 5, one of these, is the one account with recovery on: its guardian, account 0, may replace
its keys alone, the network's shortest transfer delay (its owner delay, the shortest recovery delay
it may set) after the block that requests it. Its recovery key is derived as the funded keys are,
under another tag (`RECOVERY_KEY_TAG` in `crates/starknet-pq-devnet/src/chain_params.rs`), so anyone
can derive it too. At nonce 1 after setup, account 0 signs a recovery alone. That change makes the
recovery key the account's one key, at a threshold of 1. Like every change it cancels the account's
waiting payments, and the transaction simulator sends nothing from the account until it is due; it
then signs the account's payments with the recovery key, with account 0's. When it starts, the
simulator logs the account it recovers (`the transaction simulator recovers this account by its
guardian account=5 address=… recovery_key_hash=… nonce=1`), so that `spq_getAccount` can show the
recovery: a `pending_change` whose `signer_set` is `guardian`, `due` once in force, and the recovery
key alone in the config `in_force`. A devnet of fewer than 6 accounts has no account 5, and no
recovery.

Every fourth funded account, those of index 3 modulo 4, waits ten block intervals instead, held
within the network's transfer delays (at least the shortest, so 3 minutes under 18-second blocks,
and at most 2 days, the longest), for its transfers and for its owner's config changes, so that the
transaction simulator can cancel its payments. Once a block includes one, the simulator sends that
account's next transaction ahead of the other accounts' turns: a config change that changes nothing,
signed by the account's key alone. Like every change it raises the account's cancel count, and the
release phase that reaches the payment drops it as canceled
(`spq_releases_total{effect="dropped_canceled"}`). A node refuses the account's transfers until the
change is due, that long delay after its block, and the transaction simulator sends nothing from the
account while the node shows that change not yet due.

The same accounts then overdraw: a payment of 1,000,000,000 and, once a block includes it and again
ahead of the other accounts' turns, a transfer from the account to itself of all its balance but the
most that transfer can cost in fees. A block takes the second, since a request that waits needs the
balance to cover only its own fee, and so it spends the first one's amount while that one waits.
The release phase pays the first and drops the second for insufficient funds
(`spq_releases_total{effect="dropped_insufficient_funds"}`), unless the account received enough
meanwhile to cover both, as when another of these accounts pays it its 1,000,000,000; if it reaches
the second first, both being due in the same second, it pays both, the second to the account itself.
The transaction simulator sends nothing from the account until neither waits or its balance covers
both again.

The network's watchtowers, the only accounts whose alerts it takes and the only ones a config may
name as watchtowers (code 36 otherwise), are up to three funded accounts: those of even index just
below the last one of even index, account 0 left out (504, 506 and 508 of 512; 248, 250 and 252 of
256). A devnet of 5 to 8 accounts has as many as fit above account 0, and one of 2 to 4 has none.
Each signs alone, and anyone can derive its key. The devnet's transaction simulator sends no alert;
the accounts are at the top of the funded range so that a person can use them next to it.

To use funded accounts by hand next to the devnet's transaction simulator, start it with
`--tx-simulator-accounts N` (`TX_SIMULATOR_ACCOUNTS=N scripts/devnet.sh`): it pays between the first
`N` funded accounts only, and neither spends from the others nor pays them. With `N` the funded
count less twelve (500 of 512), that leaves the watchtowers to people too.

Several transaction simulators can run on one network when each pays between a range of the
funded accounts of its own: `--tx-simulator-first-account F --tx-simulator-accounts N` pays between
accounts `F` to `F+N-1`. Ranges that overlap make two simulators sign different transactions for
the same account and nonce, and only one of each is included. Without `--tx-simulator-accounts`,
the range runs from `F` to the last funded account.

## Reading the logs

Each process prints a status line every few seconds (`h=… tip=… peers=… pool=…`, and `proven=…`, the
height where its proven chain ends; for the transaction simulator also `sent`, `confirmed`,
`pending`, and `waiting`, `released`, `dropped` for the payments of accounts whose transfers wait)
and logs these events; a miner, which is no node, prints the status line of "A miner on a producer's
mining RPC" above:

| Line | Meaning |
|---|---|
| `block producer started … height=H` | the process is up; `H` > 0 means it continued from its data directory |
| `new tip height=H added=N txs=T producer=…` | the chain grew by `N` blocks (more than 1 after a sync); `producer=own` for its own block |
| `reorg … dropped=D added=N` | `D` blocks left the chain for a branch with more work |
| `block production paused: no template` / `block production resumed` | the producer is catching up, then announcing candidates again |
| `peer connected` / `peer disconnected … peers=N` | a connection opened or closed, with the count after it |
| `configured peer unreachable … attempts=N` (warning) | a `--peer` address refuses connections; it is dialed again every 5 s |
| `no peer: payments paused` (warning) / `connected: payments running` | the transaction simulator lost or regained its producers |
| `the transaction simulator recovers this account by its guardian account=5 address=… recovery_key_hash=… nonce=1` | at the transaction simulator's start: the account it has recovered, the hash of the key the recovery installs and the nonce it is sent at (above) |

`--verbose` adds the per-transaction and per-connection detail.

## Metrics

With `--metrics-listen ADDR` a process answers `GET /metrics` on `ADDR` with its figures in the
Prometheus text format, read at the moment of the scrape. A miner, which runs no node, has only
`spq_info`, `spq_process_start_time_seconds` and the rows marked (miner). The endpoint is not authenticated.
Names ending in `_total` are counters since the process started. The four marked as histograms
count since the process started too, as `_bucket{le}`, `_sum` and `_count` series in seconds.
The others are gauges.

| Metric | Meaning |
|---|---|
| `spq_info{network, scheme, role}` | always 1; `scheme` is the names of the network's schemes joined by commas; `role` is `producer`, `relay`, `tx-simulator`, `prover` or `miner`. A miner's has `role` alone: it runs no node and knows no network id or scheme |
| `spq_process_start_time_seconds` | when the process started |
| `spq_difficulty_hashes`, `spq_block_interval_target_seconds` | expected hashes per block at the tip's target; the network's block interval, which the difficulty adjustment holds and the timeouts are multiples of |
| `spq_chain_height`, `spq_chain_tip_hash_prefix` | the tip: its height, and the first six bytes of its hash as a number, equal on processes with the same tip |
| `spq_chain_tip_timestamp_seconds`, `spq_chain_tip_base_price`, `spq_chain_tip_gas_used` | the tip's header |
| `spq_chain_gas`, `spq_chain_blocks_with_txs`, `spq_chain_own_blocks` | the main chain above genesis: its gas, its blocks with transactions, its blocks that pay this producer's reward address (those a miner mined for another address are not among them) |
| `spq_chain_reorgs_total`, `spq_chain_blocks_dropped_total`, `spq_chain_reorg_max_depth` | reorgs, the blocks they took out of the chain, and the deepest one |
| `spq_proven_height` | the height of the last block of the node's proven chain (design section 8.4), 0 while it has none: a chain proof the node verified attests which keys signed the transactions of the blocks up to it, and nothing of their headers, state or execution |
| `spq_peers` | connected peers |
| `spq_pool_txs`, `spq_waiting_txs` | transactions in the pool and in the waiting cache |
| `spq_pending_held_bytes` | bytes of the transactions held in memory for pending blocks alone |
| `spq_txs_pooled_total`, `spq_txs_waiting_total`, `spq_txs_refused_total` | where arriving transactions went |
| `spq_txs_dropped_in_template_total` | pool transactions dropped because they failed in a block the producer built for a template |
| `spq_signatures_verified_total`, `spq_signatures_invalid_total` | transaction signatures verified; those that did not verify |
| `spq_blocks_invalid_total{validation}` | blocks that failed `stateless` or `state` validation |
| `spq_chain_blocks_connected_total`, `spq_chain_blocks_disconnected_total` | blocks that joined the chain, a block again each time it joins, and blocks reverted off it |
| `spq_chain_txs_connected_total`, `spq_chain_txs_disconnected_total` | the transactions of those blocks; their difference is what the chain gained |
| `spq_releases_total{effect}` | delayed transfers the release phases of those blocks examined, by what they did with each: `released`, `rescheduled` (an alert of a watchtower moved it later), `dropped_canceled` (a config change of the sender canceled it) or `dropped_insufficient_funds` |
| `spq_block_interval_seconds` | histogram: the time between the timestamps of a block that joined the chain and of its parent, to the second; the first block after genesis is not measured |
| `spq_messages_total{message, direction}`, `spq_message_bytes_total{message, direction}` | protocol messages `received` and `sent`, and the bytes they took on the wire, by kind of message (`Txs`, `BlockAnnounce`, …) |
| `spq_message_handling_seconds_total{message}` | time the node took to handle the messages it received, by kind: for `Txs` it is mostly signature verification, for `BlockAnnounce` and `BlockTxHashes` validation and execution |
| `spq_message_send_wait_seconds{message}` | histogram: the time a message written to a peer took from being queued to it to being written to its connection, by kind. It is the wait behind the messages queued to that peer before, so a `BlockAnnounce` in the buckets of 100 ms and more means announcements wait behind replies (P2P design 1.4) |
| `spq_interval_syncs_total{outcome}` | syncs of an interval of blocks from proofs (design section 8.5), by how each ended: `committed` (its blocks were written without their signatures), `declined` (its peer listed nothing, not in time, or an interval the node does not take; the next peer is asked), `faulted` (its peer sent what no honest peer sends, or stopped answering, and is disconnected if still connected) or `abandoned` (its peer left before the interval was fetched). Each sync started is counted once. A node that syncs by signatures although its peers hold proofs shows declines and faults here |
| `spq_proofs_verified_total`, `spq_proofs_rejected_total`, `spq_proof_verification_seconds_total` | authorization proofs of listings that verified and that did not, and the time spent verifying them. A proof is verified on a thread of its own, so this time is not in `spq_message_handling_seconds_total` |
| `spq_storage_file_bytes` | (with `--data-dir`) size of the database file |
| `spq_mining_calls_total{method}` | (with `--mining-listen`) calls on the mining port that reached a method: `createauxblock`, `submitauxblock`, `help`, `getnetworkinfo`, and `other` for every method the port does not serve |
| `spq_mining_submissions_total{outcome}` | (with `--mining-listen`) calls of `submitauxblock` that were answered (one whose caller hangs up first is counted by its method alone), by what became of them: `stored` (answered `true`, the block joined the chain); `proof_fails`, `transaction_gone` and `not_connected` (answered `false`: the proof fails, or passes and a transaction of the block is gone, or its state validation fails); and by error code `wrong_params` (-1), `wrong_type` (-3), `unknown_block` (-8), `syncing` (-10), `undecodable_proof` (-22) and `internal` (-32603) |
| `spq_mining_requests_refused_total{reason}` | (with `--mining-listen`) requests the mining port refused before it read a method: `authentication` (401), `malformed` (what is not an HTTP request, another path or HTTP method, a body that broke off, or a body that is not one call), `too_large` (413), `timed_out` (a body that did not arrive in time, or a connection closed before its first request's head did) and `over_capacity` (429) |
| `spq_miner_threads`, `spq_miner_hashes_total` | (miner) threads that hash, and the SHA-256d hashes they computed: its rate is the miner's hash rate |
| `spq_miner_proofs_total{outcome}` | (miner) proofs of work it found: `accepted` and `refused` (the producer answered `submitauxblock` with `true` and with `false`), and `failed` (the call failed or timed out, or the miner dropped the proof without calling: its work was no longer among the last `createauxblock` answers it remembers) |
| `spq_miner_polls_failed_total` | (miner) calls of `createauxblock` that gave no work: the call failed, timed out or answered what is not work |
| `spq_tx_simulator_accounts`, `spq_tx_simulator_balance` | (tx-simulator) its accounts and the sum of their balances |
| `spq_tx_simulator_txs_sent_total`, `spq_tx_simulator_txs_confirmed`, `spq_tx_simulator_txs_pending` | (tx-simulator) payments sent, included now, and waiting for a block |
| `spq_tx_simulator_rebroadcasts_total`, `spq_tx_simulator_txs_reverted_total` | (tx-simulator) announcements repeated; confirmed payments a reorg took out |
| `spq_tx_simulator_transfers_waiting`, `spq_tx_simulator_transfers_released`, `spq_tx_simulator_transfers_dropped` | (tx-simulator) payments of accounts with a transfer delay that the chain includes: those no block has released or dropped yet (a config change's cancel included, until a release phase drops it), those released, and those dropped, as the node's status index tells (a reorg can lower the last two) |
| `spq_tx_simulator_payment_interval_seconds`, `spq_tx_simulator_payment_gas` | (tx-simulator) the time between two payments and the gas of each from an account that pays in its block (one from an account whose transfers wait pays its guardian's signature and the weight of its release on top): the block interval over the first is the payments per block it paces, and that times the second about the gas per block. That is `TXS_PER_BLOCK` up to the interval's rounding down to the millisecond and its floor of 10 ms: 141 a minute paces 141.18, 1024 per 10 seconds 1000 |
| `spq_tx_simulator_inclusion_seconds` | (tx-simulator) histogram: from sending a payment to first seeing it included, to the second and no finer than the transaction simulator reads its accounts |
| `spq_tx_simulator_signing_seconds` | (tx-simulator) histogram: time to sign a payment |

