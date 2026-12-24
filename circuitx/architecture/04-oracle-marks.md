# 04 — Oracle & marks

## Role

Choose price feeds and turn them into an **index** and a **mark** that risk can use without treating a bad print as a real move.

The mark drives:

- Unrealized PnL
- Maintenance margin and liquidations
- Funding
- CLOB bands and circuit breakers
- Collateral valuation when collateral is not already the unit of account

The oracle is not the order book. The book sets trade price. Last trade is display only. A single venue print never liquidates an account.

Pragma is the primary crypto feed on current Starknet. How to read it, and which checks CircuitX adds, is in [13 — Pragma data feeds](./13-pragma-feeds.md).

## Price types

| Price | Use |
| --- | --- |
| **Index** | External fair reference after CircuitX validation |
| **Mark** | Price for PnL and liquidation. Index plus a bounded basis, smoothed so one print cannot jump the mark |
| **TWAP** | Lagging check. Used to confirm a move, not as the live mark |
| **Last / mid** | Display and discovery |
| **Collateral price** | Value of a non-USD collateral asset, with a haircut |

```text
Publishers / venues
        │
        ▼
Oracle adapter (Pragma median, or the market's named feeds)
        │  reject: zero, thin quorum, stale, depreciating, jump
        ▼
Index
        │
        ├── mark engine (bounded move + short confirmation)
        │         │
        │         ├── PnL
        │         ├── margin / liquidation
        │         ├── funding
        │         └── book bands
        │
        └── TWAP / realized volatility (confirmation and margin floors)
```

## What a reliable feed must provide

A feed is usable for a market only if CircuitX can see:

1. The price and its decimals
2. How many independent sources sit behind it
3. When it was last updated
4. That the pair is still published, not depreciating
5. A second reference, or an explicit decision that the market stays halted without one

Pragma returns the first three and does **not** refuse a bad read. The consumer must reject it. See [13](./13-pragma-feeds.md).

## Feed choice by market

| Market | Primary | Backup | Notes |
| --- | --- | --- | --- |
| BTC, ETH, STRK perps | Pragma spot median | Second venue composite, or Pragma TWAP as confirmation | Prefer pairs Pragma marks low risk: BTC/USD, ETH/USD, STRK/USD |
| Other crypto | Pragma if the pair is listed and not high-risk without extra guards | Halt if quorum fails | High-risk pairs (thin liquidity) get wider confirmation and lower leverage |
| USDC / USDT collateral | Pragma USDC/USD or USDT/USD | Depeg halt | Do not assume a stablecoin is always 1 |
| Stocks and TradFi | Named session feed for that market | Halt outside the session if no reliable print | Pragma’s listed set is crypto. Do not invent a Pragma pair for an equity |
| LST collateral, if ever accepted | Conversion-rate feed, not the thin market rate | Reject market-rate LST prices | Pragma warns against production use of thin LST market rates |

A market does not list until its feed passes these checks on historical data: stale gaps, source count, and moves large enough to liquidate a max-leverage account.

## Validation before a price becomes index

Every read, including Pragma’s `get_data_median`, must pass all of these. Failure keeps the last **good** index only for display. It does not become a new liquidation mark.

| Check | Reject when |
| --- | --- |
| **Non-zero** | `price == 0`. Pragma returns zeros when a pair has no usable source |
| **Quorum** | `num_sources_aggregated` below the market minimum. Default minimum is 3. A median of 1 is one publisher’s last value |
| **Freshness** | `now - last_updated_timestamp > max_age`. Pragma does not compare the timestamp to the current time |
| **Decimals** | Decimals differ from the market’s configured scale |
| **Status** | Pair is depreciating, or the feed is on the do-not-use list |
| **Jump** | Move versus the last good index exceeds `max_jump` and the move is not confirmed |
| **Cross-check** | Backup differs from primary by more than `max_divergence`, when a backup exists |
| **Clock** | Timestamp is in the future beyond a small skew allowance |

`max_age` is tighter than Pragma’s own aggregation window. Pragma discards entries older than one hour **relative to the newest entry of the pair**, not relative to now. A feed nobody publishes can keep returning its last price, with one source and an aging timestamp, until CircuitX rejects it.

Suggested starting ages, to be set per market after backtesting:

| Feed | `max_age` |
| --- | --- |
| BTC, ETH, STRK | Short. A liquidation mark older than the market’s heartbeat is stale |
| Wider crypto | Longer than majors, still far below one hour |
| Stocks / TradFi | Tied to the session ([14](./14-stocks-tradfi-sessions.md)). A Friday close is not fresh on Saturday for new risk |

## From index to mark

The mark should follow a real market and ignore a wick that reverses inside the confirmation window.

```text
raw_index = validated median
basis     = clamp(book_mid - raw_index, -basis_cap, +basis_cap)
target    = raw_index + basis
mark      = move mark toward target by at most max_mark_step per update
```

Rules:

1. Book mid may influence the mark only inside `basis_cap`. A thin book cannot drag the liquidation price.
2. A jump larger than `max_jump` does not move the mark immediately. Hold the previous mark, record the candidate, and accept it only if later reads stay beyond the jump for `confirm_window`.
3. If the candidate reverses inside the window, discard it. That is a wick, not a new mark.
4. If the candidate holds, accept it and let the mark catch up at `max_mark_step`. Liquidations then see the move, not a one-tick spike.
5. TWAP over a short window is the confirmation reference. If spot and TWAP disagree by more than the market’s band, do not liquidate on the spot print alone.
6. Realized volatility from Pragma’s computational feed, where the pair supports it, can widen the confirmation band. It does not replace the median.

This is how volatility is handled without false liquidations: a real trend still moves the mark, after confirmation. A single manipulated or empty-book print does not.

## Manipulation resistance

| Attack | Defense |
| --- | --- |
| Push one venue, or one publisher | Median across sources. Require the quorum |
| Wash the CircuitX book, then liquidate others | Book mid is capped before it enters the mark. Last trade is unused |
| Let a dead feed keep quoting yesterday’s price | Freshness against current time, plus source-count floor |
| Remove a source and leave zeros | Reject `price == 0` and `num_sources_aggregated == 0` |
| Use a high-risk thin pair at major-pair leverage | Pair risk tier sets max leverage, confirmation window, and OI cap |
| Depeg collateral and count it at 1 | Collateral priced from its own feed, with a haircut and a depeg halt |
| Update mark while feeds disagree | Freeze liquidations when primary and backup diverge |
| Replay an old good price | Timestamp and sequence committed with the mark used by a settlement batch |

A settlement batch commits the mark id, price, timestamp, and source count used for its liquidations and margin checks. The proof must use that committed mark, not a later reread.

## When the mark is invalid

| State | New risk | Cancels | Liquidations | Book |
| --- | --- | --- | --- | --- |
| Fresh, quorum met, inside bands | Allowed | Allowed | Allowed on the confirmed mark | Bands enforced |
| Jump unconfirmed | Allowed only if the order does not depend on the candidate | Allowed | Paused | Bands use the held mark |
| Stale, thin, zero, or divergent | Rejected | Allowed | Paused | Reduce-only or halt crossing |
| Feed down past `halt_after` | Rejected | Allowed | Paused | Halt |

Pausing liquidations during an invalid mark is required. Liquidating on a stale price is a false liquidation. Leaving positions open during a halt is the smaller risk, and new risk is already stopped.

## Collateral pricing

Collateral rules live with margin in [05](./05-risk-margin.md). The oracle’s job is the price those rules consume.

- USDC is the default unit of account. It is still marked to USDC/USD.
- USDT, if accepted, is marked to USDT/USD.
- A stablecoin outside its peg band is valued at the feed price, then haircut, then rejected as new collateral if the depeg exceeds the halt band.
- Non-stable collateral, if added later, uses its own validated index and a larger haircut. It is never marked from the perp’s last trade.

## Stocks and TradFi

These markets need session awareness. The full clock, close, gap, halt, and corporate-action rules are in [14](./14-stocks-tradfi-sessions.md).

- During the session, use the named feed with the same zero, freshness, and jump checks.
- Outside the session, do not invent a crypto-style continuous print. Hold the last confirmed close mark for display of existing positions. That held mark is not a liquidation mark. Do not open new risk on a closed session.
- A gap at the open is a real move. Confirm it across the open window before liquidating, and use a wider band than crypto majors. Do not treat the gap as a wick by default, and do not liquidate on the first print of the open.

## Monitoring

Record, per market:

- Last accepted index and mark
- Source count, age, and reject reason
- Jump candidates that were discarded
- Time spent with liquidations paused
- Divergence between primary, backup, and TWAP

A feed that repeatedly fails quorum or freshness is disabled for new markets and halted for open ones. Historical Pragma reads are the backtest input before a pair’s parameters go live.

## Non-goals

- Using CircuitX last trade as the liquidation mark
- Trusting a Pragma price that failed the consumer checks
- Liquidating on an unconfirmed jump
- Treating Pragma’s one-hour relative window as a freshness check
- Pricing equities from a crypto pair that happens to share a ticker
