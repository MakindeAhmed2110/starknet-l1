# 00 — System overview

## What CircuitX is

A perpetual venue for **crypto, stocks, and TradFi** whose settlement converges on **Starknet L1** post-quantum authorization (hash-based signatures, STARK-aligned proofs).

Matching runs off-chain. Settlement does not trust the matcher: a batch becomes final only after its STARK proof is accepted. Custody exits use Starknet L1 post-quantum authorization.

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
│ IM / MM / OI  │◄───►│ (swappable)     │◄───►│ index / book    │
└───────┬───────┘     └────────┬────────┘     └────────┬────────┘
        │                      │                       │
        │              ┌───────┴────────┐              │
        │              │ Off-chain CLOB │              │
        │              │ price-time book│              │
        │              └───────┬────────┘              │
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

## Stable spine vs swappable matching

| Stable (do not rewrite) | Swappable (evolve A → C) |
| --- | --- |
| Accounts / auth binding | AMM quote engine |
| Collateral vault & equity ledger | CLOB order book + matcher |
| Risk (IM/MM, OI) | Hybrid router (pool vs book) |
| Oracle / mark pipeline | Fill source attribution |
| Funding & liquidation rules (params may change) | Who provides liquidity |
| Settlement batches, STARK proofs, PQ exits | Matcher latency. The book stays off L1 |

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
