# 02 — Accounts & authorization

## Role

Bind a human session to a **trading account** and eventually to a **Starknet L1 PQ account**, so every fund-moving action has a clear signer story.

## Pieces

```text
┌──────────────┐     ┌──────────────────┐     ┌─────────────────────┐
│ Login        │────►│ Funds wallet     │────►│ Trading account     │
│ (Privy /     │     │ (Starknet addr)  │     │ (equity + positions)│
│  wallets)    │     └────────┬─────────┘     └──────────┬──────────┘
└──────────────┘              │                          │
                              │ Track B                  │
                              ▼                          ▼
                     Starknet L1 PQ account      session / API keys
                     (hash-based auth)           (trade intents only)
```

| Concept | Job |
| --- | --- |
| **Login identity** | Create / recover access (email, EVM, Solana, Starknet) |
| **Funds wallet** | Holds gas + deposit/withdraw endpoint |
| **Trading account** | Margin equity, positions, open orders |
| **Session signer** | Place/cancel orders without re-signing every click |
| **L1 PQ account** | Final settlement authorization on Starknet L1 |

## Rules

1. Deposit / withdraw always require **funds-wallet** (or L1 PQ) authorization — never session-only. Settlement batches may include the debit only after that authorization path can pay it. See [10](./10-settlement-pq.md).
2. Session keys can trade inside risk limits; they cannot change withdraw addresses.
3. Track A may use current Starknet / bridge crypto; Track B moves fund ops to **hash-based** L1 auth.
4. One live “fund-critical” path per account at a time where L1 requires it (align with L1 single-live-tx culture where applicable).

## Phase impact

| Phase | Auth change |
| --- | --- |
| A / B | Session + funds wallet on current rails |
| C + PQ settlement | Same UX; settlement txs verify under L1 PQ schemes |

Matching mode (AMM vs CLOB) does **not** change who owns the account. It only changes how fills are produced.
