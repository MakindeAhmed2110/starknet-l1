# 06 — AMM pool (Phase A peer-to-pool)

## Role

Bootstrap execution: traders buy/sell perps **against a shared pool**, with quotes anchored to the **oracle mark**.

This is peer-to-pool, not Uniswap spot x*y=k as the product. Inventory and skew matter more than a constant product curve — but the user-facing idea is the same: **you trade the pool, not a waiting maker**.

## Components

```text
┌────────────────────────────────────────────┐
│ AMM engine                                 │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  │
│  │ Quote    │  │ Inventory│  │ Impact / │  │
│  │ (mark ±  │  │ & skew   │  │ fees     │  │
│  │ spread)  │  │          │  │          │  │
│  └────┬─────┘  └────┬─────┘  └────┬─────┘  │
│       └─────────────┼─────────────┘        │
│                     ▼                      │
│              fill → risk → vault           │
└────────────────────────────────────────────┘
         ▲
         │ mark
    Oracle adapter
```

| Piece | Job |
| --- | --- |
| **Quote** | Bid/ask from mark, base spread, funding premium optional |
| **Skew** | Widen / shift quotes as net inventory or OI imbalance grows |
| **Impact** | Larger size → worse price (depth parameter) |
| **Pool inventory** | Net exposure the protocol / LPs warehouse |
| **LP shares** (optional) | Claim on pool PnL / fees in Phase A/B |

## Quote sketch

```text
mid      = mark + basis_adjust
half     = base_spread + skew(inventory) + impact(size)
buy_ask  = mid + half
sell_bid = mid - half
```

Clamp: if quote would violate oracle deviation band → reject market or reduce size.

## Order path (market)

```text
1. User submits market order (side, size, lev, slip limit)
2. Risk: IM / OI / lev
3. AMM: compute fill price(s); maybe walk impact curve
4. If price worse than slip limit → reject
5. Vault: lock margin; apply fees
6. Position store: open/adjust
7. Inventory: update pool skew
8. Emit Fill(source=pool)
```

Limit orders in Phase A can be “virtual”: rest offchain and execute when mark crosses — or wait for hybrid/CLOB.

## Pool health

```text
health ~ f(collateral buffer, net inventory, OI, mark volatility)
```

When health is low:

- widen spreads
- cut max size
- raise fees
- pause increases (reduce-only)

## What this component must export for migration

Stable events / posts so CLOB can coexist:

```text
Fill { account, market, side, size, price, source: pool, ts }
InventorySnapshot { market, net, ts }
```

Hybrid router ([01](./01-market-models.md)) consumes the same `Fill` shape from book or pool.
