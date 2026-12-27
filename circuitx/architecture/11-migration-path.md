# 11 — Migration path (current rails → native PQ)

## Principle

**Change who signs custody. Do not rewrite the trading spine.**

The trading spine is already the destination model: off-chain CLOB, session keys for orders, one fill schema, one vault, confirmed marks, STARK batches. Track A (current Starknet rails) and Track B (Starknet L1) share that spine. Migration moves deposits, withdrawals, and forced exits onto L1 hash-based authorization.

This is not a matcher rewrite. The AMM path is retired ([06](./06-amm-pool.md)).

## Timeline (logical)

```text
P0 live product          P1 PQ testnet           P2 native settlement
current rails            same book, L1 accounts  proven batches + PQ exits
───────────────►         ───────────────►        ───────────────►
session keys trade       grants from L1 account  withdrawals need L1 auth
vault on current rails   vault + L1 binding      forced exit from last root
oracle checks already    same mark rules         committed marks in proof
```

Phase labels P0–P4 live in [`../ARCHITECTURE.md`](../ARCHITECTURE.md). This chapter is the rewiring order.

## Step-by-step

### 1. Freeze the fill and position contract

Ship one `Fill` and one net position per `(account, market)` ([08](./08-orders-positions.md)). Vault, risk, and settlement consume only that. No `source: pool`.

### 2. Keep matching off-chain

The book stays off L1 on both tracks. Price-time rules in [07](./07-clob-matching.md) do not change when custody moves.

### 3. Bind sessions to the funds account

On current rails the funds wallet grants sessions. On the native path the L1 account grants them. A session still cannot withdraw ([02](./02-accounts-auth.md)).

### 4. Prove batches before calling equity settled

A match is not withdrawable until its batch proof is accepted ([10](./10-settlement-pq.md)). Track A may record the accepted root in a settlement contract or verified service. Track B checks the proof and moves the resulting custody on L1.

### 5. Move custody signatures

Deposit, withdrawal, forced exit, and exit-address changes wait for funds-account authorization. On the native path that is hash-based L1 authorization. Session traffic stays off L1.

### 6. Keep marks and liquidations on the confirmed mark

Pragma remains the crypto feed on current Starknet until a PQ-path source exists. Consumer checks, confirmation, and session rules for stocks/TradFi do not wait for L1 ([04](./04-oracle-marks.md), [14](./14-stocks-tradfi-sessions.md)).

### 7. Reissue grants, do not import current-rail custody

Trading account ids stay stable. Session grants are reissued under the L1 account. An old current-rail grant does not become L1 custody authority.

## Per-component checklist

| Component | Current rails | Native PQ path |
| --- | --- | --- |
| Matching | Off-chain CLOB | Same CLOB and fill schema |
| Accounts | Funds wallet grants sessions | L1 account grants sessions |
| Orders | Session signatures | Same session signatures |
| Vault | Settled vs live buckets | Same buckets, L1 custody |
| Oracle | Pragma + consumer checks; session feeds for stocks/TradFi | Same checks, committed into batches |
| Settlement | Accepted root, current vault | Proof, then L1 balances and exits |
| Withdraw / forced exit | Funds wallet | L1 hash-based authorization |

## Failure modes to avoid

1. Two equity ledgers, one for “live trading” and one for L1
2. Treating a session key as custody because L1 is slow
3. Asking L1 to verify a hash-based signature on every order
4. Marks taken from last trade with no oracle band
5. Paying forced exit from the live matcher instead of the last accepted root
6. Reintroducing a pool to “help” markets that have no makers

## Done when

A market matches on the CLOB, settles in accepted STARK batches, and lets a user deposit, withdraw, and force-exit under Starknet L1 PQ authorization, without a second trading ledger and without an AMM.

## Related

- Settlement: [10](./10-settlement-pq.md)
- Forced exit: [16](./16-forced-exit.md)
- Accounts: [02](./02-accounts-auth.md)
- Market models: [01](./01-market-models.md)
- Parent phases: [`../ARCHITECTURE.md`](../ARCHITECTURE.md)
