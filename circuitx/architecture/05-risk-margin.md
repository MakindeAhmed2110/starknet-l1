# 05 — Risk & margin

## Role

Decide whether a proposed order / fill is allowed, and when a position must be reduced or liquidated. Independent of whether the fill came from the **pool** or the **book**.

## Inputs

```text
account equity (vault)
positions + open orders
mark prices (oracle)
market config (max lev, IM/MM rates, OI caps, lot/tick)
proposed order / fill
```

## Core checks

| Check | Meaning |
| --- | --- |
| **Initial margin (IM)** | Enough free equity to open / increase |
| **Maintenance margin (MM)** | Below → liquidatable |
| **Leverage cap** | Per market / per account |
| **OI / skew cap** | Protect pool (A) and system (all phases) |
| **Lot / tick** | Size and price granularity |
| **Reduce-only / close** | Allowed even near limits when shrinking risk |

## Margin math (sketch)

```text
notional     = size * mark
IM_required  = notional * im_rate   (or f(leverage))
MM_required  = notional * mm_rate
free_after   = equity - sum(IM on positions) - locks on resting orders
```

Exact formulas live in implementation; this doc fixes the **interfaces**.

## Phase differences

| | AMM | CLOB |
| --- | --- | --- |
| Pre-trade lock | Margin for fill immediately | Margin for resting order + eventual fill; makers lock worst-case size on both sides |
| Inventory risk | Extra **pool health** checks | Maker risk is per-account |
| Impact | Size vs pool depth affects quote & maybe IM | Size vs book depth; slippage is book |

## API surface (conceptual)

```text
risk.check_order(account, order, mark) -> Allow | Reject(reason)
risk.margin_state(account, mark) -> { free, locked, mm, liquidatable }
risk.on_fill(account, fill, mark) -> postings for vault + position store
risk.on_mark(account, mark) -> liquidatable set (for keepers)
```

Risk never “knows” AMM vs CLOB beyond fill metadata (`source`, `price`, `size`).
