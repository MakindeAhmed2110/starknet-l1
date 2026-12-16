# 03 — Collateral & vault

## Role

Single place money becomes **trading equity**, pays losses, receives profits, and exits. Matching engines come and go; the vault stays.

## Ledger view

```text
Deposit ──► Vault balance
               │
               ├── free equity      (can withdraw / open risk)
               ├── locked margin    (backing positions / open orders)
               ├── unrealized PnL   (mark-derived, not withdrawable until realize)
               └── fees / funding   (accruals)
```

## Flows

### Deposit

```text
User auth ──► lock/bridge funds ──► confirm finality ──► credit free equity
```

Idempotent `deposit_id`. Pending bridges are **not** withdrawable.

### Open risk (AMM or CLOB)

```text
Risk ok ──► free → locked (initial margin + fees buffer)
         ──► matching produces fill
         ──► position commitment / size updated
```

### Close / partial close

```text
Fill ──► realize PnL against vault
      ──► release leftover margin to free
```

### Withdraw

```text
withdraw ≤ settled free equity after risk freeze ──► PQ account authorizes release ──► debit equity
```

Matched but unproven fills are not withdrawable. See [10](./10-settlement-pq.md).

## Invariants

1. `free + locked = equity_accounting` (plus explicit fee/funding buckets if split).
2. No matching path (pool or book) credits equity without a vault posting.
3. Bad debt absorption is vault / insurance policy — not silent negative user equity without a liq event.
4. Vault balances reconcile to accepted settlement batches. A live matcher balance is not the withdrawable balance.
5. Forced exit pays from the last accepted root if batches stop.

## AMM vs CLOB

| | AMM | CLOB |
| --- | --- | --- |
| Who posts margin | Taker (and LP pool capital separately) | Maker + taker as orders rest / fill |
| Locked on open order | Usually not (market vs pool) | Yes for resting limits |
| Inventory risk | Pool / LP book in vault or pool vault | Makers’ own accounts |

Optional later: **pool sub-vault** for LP shares in Phase A/B, retired or converted when markets are CLOB-primary.
