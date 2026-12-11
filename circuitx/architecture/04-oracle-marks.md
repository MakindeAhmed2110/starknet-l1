# 04 — Oracle & marks

## Role

Provide **index** and **mark** prices for:

- AMM quotes (Phase A/B)
- Unrealized PnL
- Liquidations
- Funding
- CLOB price bands / circuit breakers (Phase B/C)

The oracle is not the order book. Even in a full CLOB, liqs and funding still need a robust mark.

## Price types

| Price | Use |
| --- | --- |
| **Index** | External fair reference (spot basket, venue composite, TradFi feed) |
| **Mark** | Internal price for PnL / liq (index ± basis smoother; may blend impact) |
| **Last / mid** | Display & discovery (book mid in CLOB; AMM mid in Phase A) |
| **Quote** | Executable AMM price after spread/skew |

```text
External feeds ──► Oracle adapter ──► index
                         │
                         ▼
                   Mark engine ──► mark
                         │
          ┌──────────────┼──────────────┐
          ▼              ▼              ▼
        AMM quote     PnL / liq      Funding
          │
          ▼
     (Phase C: band around book, not replace book)
```

## Guards

1. **Freshness** — reject marks older than `max_age`.
2. **Deviation** — reject / clamp if feed moves > `max_move` vs last good mark without quorum.
3. **Quorum** — multi-source median where markets allow (esp. stocks / TradFi).
4. **Halt** — if mark invalid, stop new risk and AMM quotes; CLOB may cancel or pause crossing outside band.

## Phase behavior

| Phase | Oracle role |
| --- | --- |
| A | Primary fill pricing + PnL/liq |
| B | Band for book fills + pool pricing + PnL/liq |
| C | PnL/liq/funding + circuit breaker; fills from book |

## Non-goals

- Using a single venue last-trade as sole liquidation mark
- Letting a stale oracle keep the AMM quoting forever
