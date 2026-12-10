---
name: verify
description: "Smoke-test a change on the real binary before committing. Use after any change to the crates a running node is made of (ledger_core, starknet-pq-p2p, -net, -producer, -miner, -storage, -wallet, -metrics, -devnet) or to scripts/, and whenever asked to verify, run or try the node."
---

# Verify a change on a running network

Tests passing does not show that the node still works. Before committing a change to anything a
running node is made of, run the real binary:

```bash
scripts/verify-devnet.sh
```

It builds `spq-devnet`, starts two block producers, a miner and a wallet on localhost, and prints one line
per step. It takes 40 to 60 seconds after the build. Most of that is waiting on the chain, which makes
about a block a second: first ten blocks, then the release phases that drop the wallet's canceled
payments and overdrafts, whose transfers wait ten block intervals. A pass looks like this:

```
ok    every process answers on its metrics endpoint (...)
ok    the chain reaches height 10 on every process (...)
ok    the second producer's API passes its health check and names the tip (...)
ok    the miner sealed the chain's blocks and the producers hashed nothing (...)
ok    the wallet's payments are included in blocks (...)
ok    the wallet's delayed payments are released on both producers (...)
ok    the wallet's canceled payments are dropped on both producers (...)
ok    the wallet's overdrafts are dropped for funds on both producers (...)
ok    both producers are on the same tip (...)
ok    no signature or block was judged invalid (...)
PASS
```

When the change touches the mining calls or the miner that is given its work over them (the
`mining_*` and `rpc_miner*` modules, `starknet-pq-miner`, the mining port of `starknet-pq-api`),
run it once more as `MINING_RPC=1 scripts/verify-devnet.sh`: the first producer then serves the
mining calls and the miner is a process on that port, whose step reads
`the miner's proofs were accepted for the chain's blocks and the producers hashed nothing`.

## Reading a failure

A `FAIL` line names the step and what the script last saw, followed by the last lines of every
process's log and the directory where the full logs are kept.

| Failed step | Look first at |
|---|---|
| any step, ending in `(<name> exited)` | That process's log, which ends with the error. `Address already in use` means another run holds the ports; set `BASE_PORT`. |
| every process answers | A process that started but does not serve its metrics endpoint. |
| the chain reaches height | The miner (its log has a `sealed a candidate` line per seal; without one, the candidates do not reach it or it finds no seal), block relay or validation. `new tip` lines show whose block each is; `spq_blocks_invalid_total` shows a rejected block. |
| the second producer's API | The second producer's log. The step's line shows the HTTP status of `/health` and the answer to `spq_getTip`: status `000` and `no answer` mean nothing answered on the API port. |
| the miner sealed | The miner's counters, or a producer that hashes. |
| the miner's proofs were accepted (`MINING_RPC=1`) | The miner's status lines in its log: `polls failed` rising means the first producer's mining port is not reached or refuses the cookie; `refused` means a proof the producer judged wrong. With `MINING_RPC=1` this log has no `sealed a candidate` lines, and a chain that does not grow is read here first too. |
| payments are included | The wallet, transaction relay or the pool. The wallet's status line reports `sent`, `confirmed` and `pending`. |
| delayed payments are released | The release phase (`spq_releases_total{effect="released"}` on each producer), or the wallet's following of its transfers through the node's status index (`spq_wallet_transfers_released`). `docs/DEVNET.md` says which accounts wait and for how long. |
| canceled payments are dropped | The config change that cancels an account's waiting transfers and the release phase that drops them (`effect="dropped_canceled"`); the wallet counts the drops it saw in `spq_wallet_transfers_dropped`. |
| overdrafts are dropped for funds | The release phase's check that the sender can still pay a transfer when it is due (`effect="dropped_insufficient_funds"`). |
| both producers are on the same tip | Block relay or fork choice. Compare the `new tip` lines of the two producers. |
| no signature or block was judged invalid | Signature verification or the validation rules. An honest network never produces either. |

Fix the cause and run it again. Do not raise `STEP_TIMEOUT_SECS` to get a pass: on a development
machine the whole run takes 40 to 60 seconds.

## What it does not cover

Reorganizations, restarts from disk, a late joiner and the difficulty adjustment have tests of
their own in `crates/starknet-pq-devnet/tests`, which CI runs. When a change touches one of those,
run that test by name as well, for example:

```bash
cargo nextest run -p starknet-pq-devnet --test partition_reorg
```

To look at a longer run by hand, `scripts/devnet.sh` runs a network until interrupted and writes
logs to `devnet-logs/`.

## Keeping this check useful

This is a smoke test: one happy path, fast, never flaky. It is not part of CI and should not
grow into a second test suite. A flow that would make the run longer or needs another process belongs
in `crates/starknet-pq-devnet/tests`. If the script fails without a real defect, fix the script
in the same change.
