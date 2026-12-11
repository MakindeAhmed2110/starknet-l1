# 10 — Settlement & post-quantum L1

## Role

Turn exchange ledger truth into **chain truth**, ending on Starknet L1 hash-based authorization.

Matching (AMM/CLOB) is above this layer. Settlement must not care whether a fill’s `source` was `pool` or `book`.

## Two tracks

```text
                    Settlement coordinator
                     (batches, ids, retries)
                              │
              ┌───────────────┴───────────────┐
              ▼                               ▼
     Track A (live)                    Track B (native PQ)
     Starknet L2 / bridges             Starknet L1
     current signatures                hash-based auth
     trading balance credits           vault ↔ L1 account
```

## What settles

| Event | On-chain effect |
| --- | --- |
| Deposit | Credit vault equity |
| Withdraw | Debit + release funds |
| Fill batch (optional P2+) | Commit position roots / balances |
| Funding batch | Apply accruals |
| Forced withdraw | Escape hatch without operator |

## Coordinator loop

```text
1. Collect finalized offchain/on-L2 events (deposits, fills, ...)
2. Build batch with idempotent ids
3. Submit Track A or Track B txs
4. Wait finality
5. Mark ledger settled; retry failures without double-credit
```

## PQ constraints

1. Fund-moving auth uses L1 schemes when on Track B — no eternal ECDSA custody island.
2. Optional STARK proof that a fill batch obeyed matching rules (esp. once CLOB is authoritative).
3. Secrets (keys, seeds) never logged.
4. Align with L1 agility: accounts can rotate schemes without rewriting the vault.

## CLOB-specific settlement note

Fully onchain CLOB may already mutate book+balances in contract storage (on L2 or L1). Coordinator then focuses on:

- bridging collateral to/from L1
- posting roots / checkpoints to L1
- escape hatches

AMM phase settles more of the **equity ledger** off the hot path and checkpoints later.
