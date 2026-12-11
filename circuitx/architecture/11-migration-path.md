# 11 — Migration path (AMM → CLOB)

## Principle

**Rewire matching. Do not rewrite the spine.**

Spine = accounts, vault, risk, oracle marks, fill schema, settlement, liquidations.

## Timeline (logical)

```text
Phase A                 Phase B                  Phase C
peer-to-pool AMM        hybrid router            onchain CLOB
───────────────►        ───────────────►         ───────────────►
pool is truth           book preferred           book is truth
oracle prices fills     oracle bands fills       oracle for mark/liq
LP inventory            LP as backstop           makers + insurance
```

## Step-by-step

### 1. Freeze the fill contract

Ship `Fill { ..., source }` and make vault/risk/positions consume **only** that. AMM already emits it.

### 2. Add book as a second producer

Introduce order store + matcher (offchain first is fine). Hybrid router:

```text
try book → else pool → emit Fill
```

No new position type.

### 3. Lock margin for resting orders

Risk gains order locks. Vault already has `locked`; use it.

### 4. Move liqs to book-first

LiquidationHandler prefers book liquidity; pool is backstop. Same handler interface.

### 5. Thin the pool

- widen pool spreads
- lower pool max size
- migrate LP capital to maker incentives / insurance

### 6. Make book authoritative onchain

- order store + match rules in verified execution (L2 contract and/or proven batch)
- operator no longer sole book of record
- settle balances / checkpoints to Starknet L1 ([10](./10-settlement-pq.md))

### 7. Retire pool per market

Market flag: `execution = clob_only`. Pool module stays in repo for bootstrap markets / TradFi cold start if needed.

## Per-component checklist

| Component | A | B | C |
| --- | --- | --- | --- |
| Accounts | live | same | + PQ settle auth |
| Vault | live | order locks | same |
| Oracle | prices fills | bands | mark/liq only |
| Risk | IM on fill | + resting | same |
| AMM | primary | backstop | optional/off |
| CLOB | — | secondary | primary |
| Funding/liq | pool exec | hybrid | book + backstop |
| Settlement | Track A | A→B | Track B / proofs |

## Failure modes to avoid

1. Two equity ledgers (one for AMM, one for CLOB)
2. Liquidations that only work against the pool after CLOB cutover
3. Marks taken from last trade with no oracle band
4. PQ settlement bolted on as a third wallet system

## Done when

A market can run **clob_only**, settle withdrawals under Starknet L1 PQ auth, and liquidate using book (+ insurance) without calling the AMM engine.
