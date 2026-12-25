# 09 — Funding & liquidations

## Role

Keep perpetual prices near the index and close accounts that can no longer back their risk.

Both paths run on the **confirmed mark** from [04](./04-oracle-marks.md), execute against the **CLOB** ([07](./07-clob-matching.md)), and settle inside the same **STARK batches** ([10](./10-settlement-pq.md)) as ordinary fills. Neither trusts last trade or an unvalidated feed.

---

## Funding

Funding transfers value between longs and shorts so the book does not drift far from the spot index for long.

### Inputs

- `index` — validated external index from the oracle adapter
- `book_mid` — top-of-book mid when both sides are present and inside the mark band
- `mark` — confirmed mark
- `funding_interval` — published per market (for example 1 hour)
- `funding_cap` — maximum positive or negative rate per interval

### Rate

```text
premium = (book_mid - index) / index, clamped to [-premium_cap, +premium_cap]
rate    = average(premium samples over the interval), clamped to [-funding_cap, +funding_cap]
```

If the book is one-sided or empty for a sample, that sample uses `mark - index` instead of `book_mid - index`, or is skipped if the mark itself is invalid.

If the mark is invalid for the interval, funding does not post for that interval. It does not invent a rate from a stale price.

On stock and TradFi markets, samples run only while the session is open and the mark is valid. A closed, pre-open, or halted interval posts no funding. See [14](./14-stocks-tradfi-sessions.md).

### Payment

```text
notional = abs(position.size) * mark_at_settlement
payment  = notional * rate
```

- When `rate > 0`, longs pay shorts.
- When `rate < 0`, shorts pay longs.
- Total debits across longs and shorts equal total credits. Funding does not create or destroy collateral.

### Settlement

Funding is applied at the interval boundary and included in the batch covering that boundary.

```text
FundingEvent {
  market_id
  interval_ts
  index, mark, rate
  postings[]   // account_id, signed delta
}
```

A funding debit reduces equity. That can bring an account closer to maintenance margin, and can make it liquidatable on the next margin check if the mark is valid. Funding itself is not a liquidation.

---

## Liquidations

Liquidation removes an account’s risk when its equity falls below maintenance margin on a valid confirmed mark.

### When an account is liquidatable

From [05 — Risk & margin](./05-risk-margin.md), all of these must hold:

1. The mark is valid.
2. The mark is confirmed, not an unconfirmed jump.
3. Account equity, using that mark and haircut collateral value, is below the maintenance requirement.
4. The breach has lasted for `liq_confirm_window`, or is a `liq_hard_breach` on two consecutive confirmed marks.
5. Liquidations are not paused by halt, divergence, or stale feed.

An account that recovers above maintenance before confirmation completes is not liquidated and pays no penalty.

### Step-by-step on the book

```text
1. Cancel the account’s resting orders on the affected markets.
   This frees resting locks and stops the account from adding risk.
2. Re-check equity. If freeing locks or closing a trivial order restored MM, stop.
3. Choose reduction size:
     partial if a smaller close restores margin above MM + buffer
     full close if partial cannot restore it, or if remainder would be below lot
4. Submit a reduce-only IOC / market liquidation order against the book.
5. Match against resting makers inside the liquidation band.
6. Apply realized PnL, liquidation fee, and penalty to the vault.
7. If size remains because the book is thin inside the band:
     route the remainder to the backstop / insurance path.
8. Record every fill and insurance delta in the batch.
```

Liquidation orders never rest. They only take liquidity.

### Partial vs full liquidation

| Case | Action |
| --- | --- |
| Reducing part of the position brings equity back above MM + buffer | Partial liquidation. Account keeps the rest |
| Partial cannot restore MM, or remaining size would fall below the market lot | Full close |
| Account has positions in several markets | Reduce largest risk contributor first, or per published market order, until equity clears MM + buffer |

Partial liquidation limits how much size hits the book at once and avoids closing a whole account for a small breach.

### Liquidation band

A liquidation order walks the book only inside `mark ± liq_band`.

- It does not print at an arbitrary price on an empty book.
- Makers resting inside the band absorb the first slice at their resting prices.
- Any size that cannot fill inside the band goes to the backstop / insurance path instead of printing far from mark.

### Fees and penalties

```text
liq_fee     = filled_notional * liq_fee_rate
penalty     = equity left after close, or configured penalty share, capped at remaining equity
```

- Liquidation fee and penalty go to the insurance fund (and liquidator / keeper reward if the market pays one).
- An account cannot be charged more penalty than its remaining positive equity.
- If the close leaves equity below zero, that shortfall is **bad debt** and is covered by insurance, not left as an unbacked negative balance.

---

## Insurance and backstop

When the book cannot absorb a liquidation inside the band, or when a fill realizes bad debt, the insurance fund and backstop account step in.

```text
┌────────────────────┐
│  Insurance fund    │◄── liquidation fees, penalties, fee share
│  (vault account)   │──► covers bad debt from underwater closes
└─────────┬──────────┘
          │
          ▼
┌────────────────────┐
│  Backstop account  │◄── takes remaining liquidation size when the book
│  (protocol / MM)   │    is too thin inside the liq band
└────────────────────┘
```

Rules:

1. **Insurance is a real vault balance.** Credits and debits are public batch fields. Nothing is minted to hide a shortfall.
2. **Backstop takes remainder, not first pick.** Makers on the book inside the band fill first.
3. **Bad debt order:**
   - first, the liquidated account’s own remaining equity
   - second, the insurance fund
   - third, if insurance is below its floor: halt new risk (reduce-only) and, only as a last resort defined in market rules, auto-deleveraging (ADL) against profitable opposing positions
4. **ADL, if ever triggered,** is deterministic from published rules (highest profit / leverage opposing accounts), recorded in the batch, and proven like any other close. It is not an operator choice.

---

## Settlement and replay

Every funding event, liquidation fill, penalty, and insurance delta settles in the batch ([10](./10-settlement-pq.md)). The checks the proof runs on those events are in [15](./15-batch-proof.md).

The STARK proof checks:

- Funding used the committed index and mark, and debits equal credits.
- Every liquidated account met the liquidation test on the committed mark.
- Resting orders for that account were cancelled before liquidation fills ran.
- Liquidation fills obeyed price-time priority and stayed inside the liquidation band.
- Penalties, bad debt, and insurance deltas conserved collateral.

Because the batch commits the marks and sequence order, any liquidation can be replayed from the previous root, the batch, and the oracle history. A private matcher log is not the record of truth.

---

## Halt conditions

| Condition | Funding | Liquidations |
| --- | --- | --- |
| Mark stale, thin, zero, or divergent | Skipped for the interval | Paused |
| Mark jump still in confirmation | Uses held mark only if valid | Paused on the candidate |
| Insurance below floor | Allowed if mark valid | Allowed only for reducing risk; new risk halted |
| Book empty inside `liq_band` | Allowed if mark valid | Remainder goes to backstop; halt new risk if backstop cannot take it |
| Settlement / L1 halt | Does not settle until batches resume | Paused if new batches cannot be proven |

---

## Invariants

1. Funding transfers between longs and shorts conserve collateral.
2. Invalid or unconfirmed marks never trigger a liquidation.
3. Resting orders of a liquidatable account are cancelled before liquidation fills run.
4. Liquidation fills stay inside `liq_band`; unfilled remainder goes to backstop, not to an arbitrary print.
5. Makers on the book inside the band fill before the backstop.
6. Insurance balance changes are public batch fields and cannot mint collateral.
7. Every liquidation is replayable from the previous root, the batch, and the committed marks.
