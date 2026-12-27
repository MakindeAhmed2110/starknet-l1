# 05 — Risk & margin

## Role

Decide whether an order may open risk, how much collateral backs it, and when a position is actually liquidatable. Margin uses the **confirmed mark** from [04](./04-oracle-marks.md), never last trade and never an unvalidated feed.

The rules below are meant to resist a manipulated print and to avoid liquidating an account because of a wick, a stale oracle, or a one-tick gap that the mark engine has not confirmed.

## Inputs

```text
account equity (vault)
positions + open orders
confirmed mark, and whether that mark is valid
index, TWAP confirmation state
collateral asset, haircut, and peg state
market config (max leverage, IM/MM, OI caps, lot/tick, risk tier)
proposed order / fill
```

If the mark is invalid, risk rejects new and increasing orders. It does not compute a liquidation from the last stored number as if it were fresh.

## Collateral rules

Trading equity is valued in the collateral unit of account, USDC by default.

| Rule | Behavior |
| --- | --- |
| **Accepted assets** | Only assets on the market’s collateral list |
| **Valuation** | `collateral_value = amount * collateral_price * (1 - haircut)` |
| **USDC** | Haircut starts at zero while USDC/USD is inside the peg band |
| **USDT**, if enabled | Own USDT/USD price and a small haircut |
| **Peg band** | Inside the band, use the feed price, not a hardcoded 1 |
| **Depeg** | Outside the halt band: no new collateral of that asset, no new risk against it, withdrawals of other assets stay subject to remaining equity |
| **Haircut** | Larger for assets that can gap or depeg. Haircut applies to margin capacity, not to the user’s displayed token balance |
| **No last-trade marks** | Collateral is never valued from the perp book |
| **Locks** | Resting orders and positions lock margin in collateral value after haircut |

```text
equity = collateral_value + realized cash + unrealized_pnl(mark) - fees - funding due
```

Unrealized profit increases equity only through the confirmed mark. Unrealized loss reduces it the same way. Profit is not withdrawable until the position is reduced and the result is realized, except for the free amount left after initial margin.

A withdrawal cannot take equity that backs positions or resting orders. It also cannot take equity while the mark is invalid, except a forced exit of already settled free balance under the settlement rules ([16](./16-forced-exit.md)).

## Core checks

| Check | Meaning |
| --- | --- |
| **Initial margin (IM)** | Free equity, after haircut, covers the increase |
| **Maintenance margin (MM)** | Below MM on a valid confirmed mark starts the liquidation path |
| **Leverage cap** | Per market, and lower when the feed tier is M or H |
| **OI cap** | Limits how much one market, and one account, can hold |
| **Lot / tick** | Size and price granularity |
| **Reduce-only / close** | Allowed when shrinking risk, including near limits |
| **Mark validity** | Increasing risk requires a valid mark |
| **Notional cap** | Max position size falls as leverage rises and as feed tier worsens |

## Margin math

```text
notional      = size * mark
IM_required   = notional * im_rate
MM_required   = notional * mm_rate
free_after    = equity - sum(IM on positions) - locks on resting orders
margin_ratio  = equity / maintenance_requirement
```

`im_rate` is at least `1 / max_leverage`. `mm_rate` is below `im_rate`, so an account is not liquidatable at the moment it opens a position that only just meets initial margin.

Maintenance requirement is the sum of `MM_required` across positions, plus a buffer for resting orders that can still fill.

Exact rates are market config. They must satisfy:

```text
mm_rate < im_rate
im_rate >= 1 / max_leverage
max_leverage lower for higher feed risk and higher realized volatility
```

## Leverage and volatility

Max leverage is a collateral rule, not only a product setting.

| Condition | Effect |
| --- | --- |
| Feed tier L, normal realized volatility | Market’s standard max leverage |
| Feed tier M | Lower max leverage |
| Feed tier H | Lowest max leverage, if the market is listed at all |
| Realized volatility above the market’s high band | Raise IM and MM floors for new risk. Do not liquidate solely because volatility rose |
| Mark confirmation in progress | No liquidation on the candidate price. Existing MM uses the held mark |
| Mark invalid | No new risk. No liquidation |

Raising margin floors when volatility rises protects the vault from the next move. It can put an account under initial margin for **new** increases. It does not by itself close the position. Liquidation still requires equity below maintenance on a confirmed mark, held for the liquidation confirmation rule below.

## Liquidation test

An account is liquidatable only when all of these hold:

1. The mark is valid.
2. The mark is the confirmed mark, not an unconfirmed jump.
3. Equity, using that mark and current collateral value, is below the maintenance requirement.
4. The breach has lasted for `liq_confirm_window`, or the breach is larger than `liq_hard_breach` on two consecutive confirmed marks.
5. Liquidations are not paused by halt, divergence, or stale feed.

```text
if mark invalid:            not liquidatable
if jump unconfirmed:        not liquidatable on the candidate
if equity >= MM:            not liquidatable
if breach shorter than window and not a hard breach: not liquidatable yet
else:                       liquidatable
```

The short window stops a single confirmed update from closing accounts that the next update would have saved, while still closing accounts that stay under water. The hard-breach path exists so a real crash is not left open for the whole window once two confirmed marks agree.

If equity recovers above MM before the window ends, the account is not liquidated. No penalty is charged for a breach that did not complete.

Partial liquidation is preferred when reducing the position restores maintenance margin. Full close is used when a partial reduction cannot restore it, or when remaining size would be below the lot.

## False liquidation cases the rules reject

| Event | Why it is not a liquidation |
| --- | --- |
| One bad publisher print that the median ignores | Index never moves on that print alone |
| Wick that reverses inside confirmation | Mark stays at the held value |
| Stale oracle still returning an old price | Mark invalid. Liquidations paused |
| Feed with one remaining source | Quorum fails. Mark invalid |
| Book last trade far from index | Last trade is not the mark |
| Book mid spike on a thin book | Basis is capped before it enters the mark |
| Collateral flicker inside the peg band | Value uses the feed, with no liquidation from a sub-band tick |
| Volatility rises while equity stays above MM | Floors may rise for new risk. Open positions liquidate only on MM breach |

## Margin while resting

A resting order locks initial margin for its remaining size at the order price, plus a fee buffer. Makers lock the worst-case fill on each resting side.

If a mark move makes free equity insufficient for resting orders, cancel rests the account can no longer support before considering the position itself liquidatable. Cancelling unsupported quotes is not a liquidation.

## Funding and margin

Funding changes equity. A funding debit can bring an account closer to maintenance margin. It uses the same confirmed mark and index as the rest of risk. Funding is not applied from a mark that failed validation. See [09](./09-funding-liquidations.md).

## CLOB locks

Risk locks margin for the resting order and the fill. Makers lock worst-case size on both sides. Slippage is book depth, not the mark.

Stock and TradFi positions use overnight margin after the session close. That can block new risk. It does not liquidate on the held close mark. See [14](./14-stocks-tradfi-sessions.md).

## API surface

```text
risk.check_order(account, order, mark) -> Allow | Reject(reason)
risk.margin_state(account, mark) -> { free, locked, mm, liquidatable, mark_valid }
risk.on_fill(account, fill, mark) -> postings for vault + position store
risk.on_mark(account, mark) -> liquidatable set, only for confirmed valid marks
risk.collateral_value(account, prices) -> value after haircut
```

Reject reasons include stale mark, thin quorum, invalid mark, insufficient initial margin, leverage cap, and collateral depeg.

Risk uses fill metadata (`source`, `price`, `size`) and the confirmed mark. It does not take the fill price as the margin price.

## Invariants

1. A liquidation price is the confirmed mark, not the fill price.
2. Invalid marks cannot open risk and cannot liquidate.
3. Collateral counts only after its own price and haircut.
4. Maintenance margin is below initial margin.
5. A breach that recovers inside the confirmation window does not liquidate.
6. Resting-order locks cannot be withdrawn.
7. Higher feed risk cannot use the major-pair leverage cap.
8. A closed stock or TradFi session does not liquidate on the held close mark.
