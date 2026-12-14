# 09 — Funding & liquidations

## Role

Keep perps tethered to index and remove accounts that can no longer back risk. Works the same whether inventory sits in a **pool** or on a **book**.

## Funding

```text
premium ≈ mark - index   (or book mid - index in CLOB, with clamps)
rate    = f(premium, time) with caps
payment = position_notional * rate
```

```text
Longs pay shorts when mark > index (typical)
Opposite when mark < index
```

Postings:

```text
FundingEvent → vault debit/credit per account → emit
```

OI imbalance in AMM phase also feeds **skew**; funding remains the continuous rebalancing incentive.

## Liquidations

```text
confirmed mark update
  → risk.margin_state
  → liquidatable only if the mark is valid, the breach is below MM,
    and the confirmation rule in 05-risk-margin.md has completed
  → LiquidationHandler
       close/reduce via matching path
       penalty → insurance / vault
       reward → liquidator (if any)
```

An invalid or unconfirmed mark pauses liquidations. A breach that recovers before confirmation does not liquidate.

### Matching path for liq fills

| Phase | How liq size is executed |
| --- | --- |
| A | Against pool (special liq spread) |
| B | Book first, pool backstop |
| C | Cancel the account’s rests, then take the book; makers absorb first; insurance / backstop if the book is thin inside the liq band |

Liquidations must remain **replayable** from marks + positions — not only from a private operator log.

## Insurance / backstop

```text
┌─────────────┐
│ Insurance   │◄── liq penalties, fees share
│ fund        │──► cover socialized loss if vault shortfall
└─────────────┘
```

Pool Phase A may treat LP buffer as first-loss; CLOB Phase C leans on insurance + maker liquidity.

## Halt conditions

- Mark stale, thin, zero, divergent, or otherwise invalid
- Mark jump still inside the confirmation window
- Insurance below floor
- Book empty and pool paused (hybrid)
- Settlement / L1 halt
