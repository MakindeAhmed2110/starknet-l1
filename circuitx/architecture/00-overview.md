# 00 — System overview

## What CircuitX is

A perpetual venue for **crypto, stocks, and TradFi** whose settlement converges on **Starknet L1** post-quantum authorization (hash-based signatures, STARK-aligned proofs).

Matching runs off-chain on a CLOB. Settlement does not trust the matcher: a batch becomes final only after its STARK proof is accepted. Custody exits use Starknet L1 post-quantum authorization.

Crypto markets trade continuously. Stock and TradFi markets follow a session calendar ([14](./14-stocks-tradfi-sessions.md)).

## Component map

```text
┌─────────────────────────────────────────────────────────────────────┐
│ Clients                                                             │
│  circuitx.trade · wallet · order ticket · portfolio · market list   │
└───────────────────────────────┬─────────────────────────────────────┘
                                │ intents (REST / WS)
                                ▼
┌─────────────────────────────────────────────────────────────────────┐
│ Gateway                                                             │
│  auth session · rate limits · market metadata · WS fanout           │
└───────────────────────────────┬─────────────────────────────────────┘
                                │
        ┌───────────────────────┼───────────────────────┐
        ▼                       ▼                       ▼
┌───────────────┐     ┌─────────────────┐     ┌─────────────────┐
│ Risk engine   │     │ Matching layer  │     │ Market data     │
│ IM / MM / OI  │◄───►│ Off-chain CLOB  │◄───►│ index / book    │
└───────┬───────┘     └────────┬────────┘     └────────┬────────┘
        │                      │                       │
        └──────────┬───────────┴───────────┬───────────┘
                   ▼                       ▼
           ┌──────────────┐        ┌──────────────┐
           │ Position &   │        │ Oracle       │
           │ order store  │        │ adapter      │
           └──────┬───────┘        └──────┬───────┘
                  │                       │
                  ▼                       │
           ┌──────────────┐               │
           │ Collateral   │◄──────────────┘
           │ vault        │   marks for PnL / liq
           └──────┬───────┘
                  │
                  ▼
           ┌──────────────┐
           │ Batch +      │──► STARK proof of the batch
           │ settlement   │──► accepted root, then custody exit
           └──────────────┘──► Starknet L1 PQ authorization
```

## Stable spine vs host of matching

| Stable (do not rewrite) | What may change without a rewrite |
| --- | --- |
| Accounts / auth binding | Matcher host and latency. The book stays off L1 |
| Collateral vault & equity ledger | Who operates the matcher |
| Risk (IM/MM, OI) | Market listing set |
| Oracle / mark pipeline | Feed vendor, if the consumer checks stay |
| Session calendars for stocks and TradFi | Holiday calendars per instrument |
| Funding & liquidation rules (params may change) | Fee tiers. Priority does not |
| Settlement batches, STARK proofs, PQ exits | Current-rail vault host vs L1 vault |

There is one matching model. It is not swappable for a pool.

## Trust sketch

```text
Trader ──signs──► Gateway / intents
                      │
                      ▼
              Off-chain matcher    ← liveness and price discovery
                      │
                      ▼
              Batch STARK proof    ← matching and balances were valid
                      │
                      ▼
              Accepted root        ← settled equity
                      │
                      ▼
              Starknet L1 (PQ)     ← deposit, withdraw, forced exit
```

Operator / matcher can be wrong on **speed**. It must not be able to **silently drain** the vault without valid user or protocol auth.

## Related

- Market models: [01](./01-market-models.md)
- Matching: [07](./07-clob-matching.md)
- Sessions: [14](./14-stocks-tradfi-sessions.md)
- Settlement: [10](./10-settlement-pq.md)
- Batch proof statement: [15](./15-batch-proof.md)
- Forced exit: [16](./16-forced-exit.md)
- Position privacy: [17](./17-position-privacy.md)
- Parent summary: [`../ARCHITECTURE.md`](../ARCHITECTURE.md)
