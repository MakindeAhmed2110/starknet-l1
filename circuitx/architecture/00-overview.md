# 00 — System overview

## What CircuitX is

A perpetual venue for **crypto, stocks, and TradFi** whose settlement converges on **Starknet L1** post-quantum authorization (hash-based signatures, STARK-aligned proofs).

Matching evolves. Settlement does not fork.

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
        │              │ Phase A: AMM   │              │
        │              │ Phase B: hybrid│              │
        │              │ Phase C: CLOB  │              │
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
           │ Settlement   │──► Track A (live Starknet rails)
           │ coordinator  │──► Track B (Starknet L1 PQ)
           └──────────────┘
```

## Stable spine vs swappable matching

| Stable (do not rewrite) | Swappable (evolve A → C) |
| --- | --- |
| Accounts / auth binding | AMM quote engine |
| Collateral vault & equity ledger | CLOB order book + matcher |
| Risk (IM/MM, OI) | Hybrid router (pool vs book) |
| Oracle / mark pipeline | Fill source attribution |
| Funding & liquidation rules (params may change) | Who provides liquidity |
| Settlement to PQ L1 | Latency path (offchain assist → onchain) |

## Trust sketch

```text
Trader ──signs──► Gateway / intents
                      │
                      ▼
              Matching (A/B/C)     ← liveness & price discovery
                      │
                      ▼
              Vault + risk         ← fund integrity
                      │
                      ▼
              Starknet L1 (PQ)     ← final authorization & settlement
```

Operator / matcher can be wrong on **speed**. It must not be able to **silently drain** the vault without valid user or protocol auth.
