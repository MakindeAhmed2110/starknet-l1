# 14 — Stocks & TradFi sessions

## Role

Crypto marks assume a 24/7 underlying. Stocks and TradFi do not.

A listed equity, index, FX pair, commodity, or rate instrument has a **session calendar**: when the underlying trades, when it is halted, and when the last official print is allowed to age. CircuitX perps on those markets follow that calendar. They share the CLOB, vault, fill schema, and STARK settlement with crypto. They do not share crypto’s continuous mark.

Pragma’s listed set is crypto ([13](./13-pragma-feeds.md)). A stock or TradFi market uses a **named session feed** for that instrument. Do not invent a Pragma pair for an equity, and do not price an equity from a crypto pair that happens to share a ticker ([04](./04-oracle-marks.md)).

These perps are **cash-settled**. They pay PnL in collateral. They do not deliver shares, contracts, or physicals.

---

## Market clock

Each session market publishes a calendar:

```text
SessionCalendar {
  market_id
  timezone                 // IANA, e.g. America/New_York
  regular_open, regular_close
  pre_open                 // optional; cancels allowed, no matching
  holidays[]
  early_closes[]
  overnight_margin_mult    // > 1
  gap_confirm_window
  close_mark_rule          // last confirmed session mark
}
```

Clock states:

| State | Meaning |
| --- | --- |
| **Closed** | Underlying session is shut, weekend, or holiday |
| **Pre-open** | Calendar says the open is approaching. Matching has not started |
| **Open** | Session is live. Matching, marks, funding samples, and liquidations follow the open rules |
| **Halted** | Exchange halt, limit-up/limit-down, or CircuitX feed halt during what would otherwise be open |
| **Opening window** | The first `gap_confirm_window` after a reopen. Gaps are confirmed here, not treated as crypto wicks |

The matcher, risk, and oracle adapter read the same calendar. A UI clock that disagrees with that calendar is wrong. The published calendar is authority.

---

## What is allowed in each state

| Action | Open | Opening window | Pre-open | Closed | Halted |
| --- | --- | --- | --- | --- | --- |
| Cancel | Yes | Yes | Yes | Yes | Yes |
| Place increasing risk | If mark valid | Only after the open print is accepted | No | No | No |
| Match / take | If mark valid and bands hold | After first accepted print, wider bands | No | No | No |
| Resting GTC | Allowed | Allowed | No new rests by default | Default: already cancelled at close | Existing rests stay unless policy cancels |
| Funding sample | Yes, if mark valid | After mark is valid | No | No | No |
| Liquidation | Confirmed mark | Only after gap confirmation | No | No | No |
| Withdrawal of settled free equity | If mark valid, same as crypto | If mark valid | Settled free equity still withdrawable if no invalid-mark freeze applies to that account | Same | Same |

Cancels stay allowed while a market cannot open risk. That is the same halt rule as [07](./07-clob-matching.md).

---

## Close

At regular close, early close, or the start of a published holiday:

```text
1. Stop matching. No new fills.
2. Cancel resting orders by default. Unused locks return. No PnL is realized by the cancel.
3. Record the last confirmed session mark as the close mark.
4. Pause liquidations. Pause new risk. Pause funding samples.
5. Apply overnight margin to remaining positions (below).
```

GTC does **not** survive the close by default. Overnight quotes against a shut underlying are how makers get picked off on the reopen gap. A market may later enable overnight rest only with overnight margin and an explicit flag. Default remains cancel-at-close.

Positions stay open. Close does not flatten anyone. Expiry of a session key is unrelated to the market session ([02](./02-accounts-auth.md)).

---

## Closed session and the held mark

Outside the session, do not invent a crypto-style continuous print ([04](./04-oracle-marks.md)).

- The **close mark** may be held for display of existing unrealized PnL.
- That held mark is **not** a fresh liquidation mark. Liquidations stay paused until the next opening window confirms a live print.
- New risk stays rejected. A trader cannot add size against Friday’s close on Saturday.
- Withdrawals still use **settled** free equity. A held close mark can freeze withdrawals if risk treats the mark as invalid for margin. Forced exit still uses the last accepted root and the last **committed valid** mark ([03](./03-collateral-vault.md), [16](./16-forced-exit.md)).

A stale last print that fails freshness is not a close mark. If the session feed dies during the open, the market halts under the same invalid-mark rules as crypto. The close-mark hold applies only after a clean session close.

---

## Overnight and weekend risk

Positions held through a close carry gap risk. The next live print can jump past maintenance margin before the book reopens.

```text
overnight_im = session_im * overnight_margin_mult
overnight_mm = session_mm * overnight_margin_mult
```

`overnight_margin_mult` is greater than 1, and larger over a weekend or holiday than over a single night. Exact values are market config, set after backtesting gaps.

Rules:

1. At close, if equity cannot support overnight margin, the account is **reduce-only** into the next open. It is not liquidated on the held close mark.
2. The account may cancel, and may reduce if the book is still matching in a closing auction window if a market defines one. Default: no closing auction; cancel rests, then wait for the next open to reduce.
3. Overnight margin does not by itself liquidate. Liquidation still requires a valid confirmed live mark ([05](./05-risk-margin.md)).
4. Weekend and holiday calendars keep the market closed. There is no “Sunday crypto” mode for a stock perp.

---

## Open and the gap

A gap at the open is a **real move**. It is not a wick by default ([04](./04-oracle-marks.md)).

```text
1. Session feed produces the first prints of the open.
2. CircuitX runs the same zero, quorum, freshness, decimals, and jump checks, against the session feed.
3. If the move versus the close mark exceeds max_jump, hold. Do not liquidate on the first print.
4. Accept the gap only if later reads stay beyond the jump for gap_confirm_window
   and a backup or official open reference agrees, when a backup exists.
5. Then let the mark catch up at max_mark_step. Bands at the open are wider than crypto majors.
6. Matching of new risk starts only after the mark is valid.
```

If the candidate reverses inside the window, discard it. That can still be a bad first print. If it holds, liquidations may run on the confirmed mark. Accounts that were under overnight margin and remain under maintenance after confirmation take the ordinary liquidation path ([09](./09-funding-liquidations.md)).

Do not liquidate on the last unofficial trade of the after-hours tape unless that print is the market’s named feed and it passed confirmation.

---

## Halts

A session market can halt while the calendar says open: exchange halt, LULD, or CircuitX feed failure.

| Cause | Matching | Liquidations | Positions |
| --- | --- | --- | --- |
| Feed stale, thin, or divergent | Halt or reduce-only | Paused | Stay open |
| Exchange halt / LULD | Halt matching | Paused | Stay open |
| Circuit breaker on the CircuitX book | Pause matching for `breaker_ms`, then reopen if mark is healthy | Paused during the pause | Stay open |

On resume, treat the first prints like an opening window if the halt lasted long enough for a gap. Cancels stay allowed throughout.

---

## Matching and makers during a session

Inside the open, the CLOB rules are unchanged: price-time, fill at resting price, bands, STP, reduce-only, post-only ([07](./07-clob-matching.md)).

Makers are expected to quote during the open, not overnight ([12](./12-market-makers.md)). Dead-man cancel still applies. At close, default cancel-all for that market.

A thin stock book is a thin CLOB. Market orders partial-fill or cancel. There is no pool fallback ([06](./06-amm-pool.md)). A market with no makers at listing stays unlisted or reduce-only until depth and the backstop are acceptable.

---

## Funding

Funding on a session market samples only while the market is **open** and the mark is **valid**.

- Closed, pre-open, and halted intervals do not invent a rate from the held close mark.
- If the interval boundary falls while the market is closed, that interval posts **no funding**.
- During the open, the rate uses the same clamped book-mid vs index rule as crypto ([09](./09-funding-liquidations.md)). The index is the validated session feed, not Pragma.

An overnight holding fee, if ever added, is a separate published cashflow. It is not silent funding from a stale close.

---

## Corporate actions

Cash-settled stock perps need explicit adjustments. The official action is committed into a batch. The matcher does not improvise.

### Split or reverse split

```text
ratio r = new_shares / old_shares     // 2-for-1 → r = 2; 1-for-2 → r = 0.5
new_size        = old_size * r
new_entry       = old_entry / r
cost_basis      unchanged in quote units
```

Notional stays continuous. Open orders are cancelled at the effective time, then the market may reopen. Marks use the split-adjusted feed. A split is not a PnL event.

### Cash dividend

On the ex-date, post a cash adjustment so the perp tracks the drop the underlying takes:

```text
dividend_cash = position.size * dividend_per_share
long pays, short receives     // if the index is the cash equity price that drops
```

The posting is zero-sum between longs and shorts, like funding, and settles in the batch covering the ex-date. It does not change size or entry. A special dividend uses the official amount committed with the batch. If the official amount is missing, the market stays halted rather than guessing.

Index perps and instruments with no cash dividend skip this posting.

### Ticker change, merger, delisting

- **Ticker change:** same `market_id`, new display symbol. Positions unchanged.
- **Merger / cash deal:** halt new risk. Cash-settle open positions at the official consideration, converted to collateral, using a committed corporate-action price. If no official price exists, halt and use the last committed valid mark only under published delist rules.
- **Delist:** reduce-only, then cash-settle at the last committed valid mark if no official close is available. Do not leave a perp listed against a dead underlying.

Corporate-action postings are vault events ([03](./03-collateral-vault.md)). They must conserve collateral. Nothing is minted to paper over a missing official price.

---

## Settlement

Session events ride in the same batches as fills ([10](./10-settlement-pq.md)):

```text
batch also commits:
  session_state
  calendar version
  close mark or live mark, with validity
  gap confirmation result
  corporate_action[]     // split, dividend, delist settle
```

The proof uses the committed session state. It does not reread a later clock. A liquidation during the opening window is valid only if the proof shows gap confirmation completed on the committed marks. See [15](./15-batch-proof.md).

Forced exit still values settled positions at the last committed valid mark. For a market that closed cleanly, that is the committed close mark, not an operator weekend quote.

---

## Listing bar

A stock or TradFi market does not list until:

1. A named session feed, with backup or an explicit halt-without-backup rule, passed historical stale, halt, and gap checks.
2. The calendar, timezone, holidays, and early closes are published.
3. Overnight margin, open bands, and `gap_confirm_window` are set from gap history.
4. Maker depth, or a decision to list thin with hard OI caps, is recorded. No pool.
5. The corporate-action source for splits, dividends, and delists is named.

---

## Invariants

1. A session market does not open new risk while closed, pre-open, or halted.
2. Cancels stay allowed in every session state.
3. The held close mark is not a liquidation mark.
4. An opening gap is confirmed. The first print does not liquidate.
5. Funding does not post from a closed or invalid session.
6. Resting orders cancel at close unless the market explicitly enables overnight rest.
7. Overnight margin can block new risk. It does not liquidate by itself.
8. Stock and TradFi prices do not come from Pragma crypto pairs.
9. Splits preserve notional. Dividends post zero-sum cash. Neither invents collateral.
10. Session state and corporate actions used by a batch are committed in that batch.
11. Cash settlement only. No share delivery.
12. Crypto session rules do not apply to these markets, and these session rules do not apply to crypto.

---

## Related

- Marks and the short stocks note this chapter expands: [04](./04-oracle-marks.md)
- Pragma is crypto only: [13](./13-pragma-feeds.md)
- Margin and liquidation test: [05](./05-risk-margin.md)
- Funding and liquidations: [09](./09-funding-liquidations.md)
- Matching and bands: [07](./07-clob-matching.md)
- Positions and cost basis: [08](./08-orders-positions.md)
- Vault cashflows: [03](./03-collateral-vault.md)
- Market makers: [12](./12-market-makers.md)
