# 08 — Orders & positions

## Role

Canonical objects every fill writes into. Matching ([07](./07-clob-matching.md)) emits fills. The position store and the vault ([03](./03-collateral-vault.md)) apply those fills. Risk ([05](./05-risk-margin.md)) decides what may be locked and what is liquidatable. Settlement ([10](./10-settlement-pq.md)) proves the resulting position state is the legal successor of the previous accepted root.

There is one fill schema and one position schema. Maker fills, taker fills, and liquidation fills all update positions through the same netting rules below. Nothing special-cases where liquidity came from.

**Law:** the position store only changes from a `Fill` (plus explicit funding events from [09](./09-funding-liquidations.md), which move cash but never size). It does not read matcher internals or operator logs.

---

## Order

An order intent arrives signed by the account or by a session inside its grant ([02](./02-accounts-auth.md)). The matcher checks signature, grant limits, tick, lot, bands, and margin before it rests or fills.

```text
Order {
  order_id              // protocol-assigned at accept
  client_order_id       // account-scoped, idempotency key (see Idempotency)
  account_id
  session_id            // signing session, or account authorization ref
  market_id
  side                  // buy | sell
  type                  // market | limit | trigger
  size                  // accepted size (original, before fills)
  remaining             // size - filled_qty, while live
  filled_qty
  price                 // limit price (limit orders)
  trigger_price         // activation price (trigger orders)
  tif                   // GTC | IOC | FOK
  post_only             // reject if it would take
  reduce_only           // may only shrink the position; never open or flip
  expire_ts             // optional; sweep cancels remainder and unlocks margin
  leverage / margin_mode
  status                // open | partial | filled | cancelled | expired | rejected
  seq                   // book sequence at accept; time priority while resting
  margin_lock_id
  created_ts / updated_ts
}
```

`post_only` and `reduce_only` are flags, not time-in-force values. A limit can be `GTC` and post-only at the same time.

### Behavior by type

Matching mechanics (priority, walk, bands, remainder policy) are in [07](./07-clob-matching.md). The position-relevant part:

| Type | Position effect |
| --- | --- |
| **Market** | Fills at resting prices level by level; IOC semantics — leftover cancels, never rests |
| **Limit** | Fills while it crosses; `GTC` remainder rests and locks margin |
| **IOC** | Fills what it can immediately; remainder cancels and unlocks |
| **FOK** | Fills entirely or not at all; a rejected FOK writes no fills and changes no position |
| **Post-only** | Must not take; if it would cross, it is rejected before any fill |
| **Reduce-only** | Fills are capped at the current position size; the excess is cancelled/rejected, never opened |
| **Trigger** | Inactive in the trigger store until the confirmed mark crosses `trigger_price`; then it activates as a market or limit order and follows that path. No fill, no lock, no position change while inactive. If the mark is invalid, it does not fire |

### Lifecycle

```text
received ──► rejected            (bad signature, off tick/lot, outside grant,
                                  insufficient margin, post-only would cross,
                                  FOK unfillable; no lock, no fills)
    │
    ▼
accepted ──► open ──► partial ──► filled
    │          │         │
    └──────────┴─────────┴──► cancelled / expired (remainder only)
```

- **Open → partial:** a fill leaves `remaining > 0`. Status is display state; `remaining` and `filled_qty` are the truth.
- **Filled:** `remaining == 0`. Terminal.
- **Cancelled / expired:** only the unfilled remainder is cancelled. Fills already executed stay executed, and the position they created stays. Cancelling never realizes PnL and never unwinds a fill.
- **Amend size down:** `remaining` decreases, time priority (`seq`) is kept, excess margin lock returns to free equity ([03](./03-collateral-vault.md)).
- **Amend size up or price change:** the resting entry is replaced — new `seq`, new priority position, margin rechecked for the new remainder. The logical `order_id` is kept; fills already executed against it are not unwound.
- **Session expiry/revocation:** the session's resting orders are cancelled by default ([02](./02-accounts-auth.md)). Positions opened under that session remain open. Expiry never liquidates.

### Idempotency

`client_order_id` is unique per account. A replay — a retried submission after a network drop — returns the original order and its current status. It does not place a second order, take a second lock, or emit a second fill. The submission result (including a rejection) is recorded against the account until the order is terminal and acknowledged by the client.

---

## Fill (universal)

Every trade print is one `Fill`. A single incoming order walking several levels emits several fills, one per resting order it meets.

```text
Fill {
  fill_id               // unique, idempotent inside a batch
  seq                   // per-market book sequence
  market_id
  maker_order
  taker_order
  maker_account
  taker_account
  taker_side            // buy | sell, from the taker's side
  size
  price                 // the resting (maker) order's price
  maker_fee             // may be negative (rebate)
  taker_fee
  source                // book
  liquidation           // bool; liquidation fills are source=book with this set
  ts
}
```

Decisions locked here:

- **One source value.** Liquidation prints are ordinary book fills with `liquidation: true` and the liquidation fee schedule from [09](./09-funding-liquidations.md). There is no separate fill schema for them, and no pool source — the starting venue is the CLOB ([07](./07-clob-matching.md)).
- **Fees ride on the fill.** `maker_fee` / `taker_fee` are charged per fill in collateral units and post to the vault immediately ([03](./03-collateral-vault.md)). They are not inputs to position size or entry price.
- **A fill is a position instruction.** Each side applies the netting rules below with the fill's size, price, and the side from that account's perspective (maker and taker see opposite sides of the same fill).

---

## Position

One net position per `(account_id, market_id)`, or flat (no record). Hedged long-and-short in the same market is not supported.

```text
Position {
  position_id / commitment    // see Commitments & privacy
  account_id
  market_id
  side                        // long | short (derived from signed qty; flat = absent)
  size                        // absolute open qty, > 0 while the position exists
  entry_price                 // size-weighted average of the fills that opened
                              // or increased the current side. Derived for display
                              // as cost_basis / size; cost_basis is the stored truth
  cost_basis                  // integer quote units: sum(qty * price) of opening fills,
                              // reduced proportionally on partial closes
  margin                      // initial margin currently locked to this position (risk-owned)
  last_applied_seq            // highest fill seq applied; replay/staleness guard
  updated_ts
}
```

Derived, never stored as truth:

```text
unrealized_pnl(long)  = size * (mark - entry_price)
unrealized_pnl(short) = size * (entry_price - mark)
```

using the confirmed mark from [04](./04-oracle-marks.md). There is **no stored `liquidation_price`** on the position: whether an account is liquidatable depends on total account equity across all positions ([05](./05-risk-margin.md)), so risk derives it account-wide. A per-position liquidation price shown in the UI is a single-position estimate, labeled as derived.

All size, price, and money math is integer — ticks, lots, and scaled collateral units. No floats anywhere in position math. `entry_price` as a decimal is a display rounding of `cost_basis / size`; PnL is always computed from `cost_basis` so repeated partial closes cannot drift.

---

## Netting: how a fill updates a position

Work in signed quantity: long is `+size`, short is `−size`, flat is `0`. A buy fill is `+qty`, a sell fill is `−qty`. Fees never enter this math. For each account on each fill:

| Case | New position | Realized PnL |
| --- | --- | --- |
| **Open** (flat → nonzero) | `size = qty`, `side = fill direction`, `entry = fill price`, `cost_basis = qty * fill price` | None |
| **Increase** (same direction) | `size += qty`; `cost_basis += qty * fill price` (entry becomes the size-weighted average) | None |
| **Decrease** (opposite, `qty < size`) | `size -= qty`; `entry_price` **unchanged**; `cost_basis` reduced by the proportional share (below) | `qty` settled against the pre-fill entry |
| **Close** (opposite, `qty == size`) | Position removed; `cost_basis` goes to zero with it. The next open starts a fresh entry | Full remaining size settled against entry |
| **Flip** (opposite, `qty > size`) | Close the old side completely, then open the residual `qty - size` in the fill's direction at the fill price | Only the closed `size` part realizes PnL; the residual is new exposure |

### Realized PnL on a close

```text
proceeds       = close_qty * fill_price
cost_removed   = cost_basis * close_qty / old_size       // integer floor division
realized_pnl   = proceeds - cost_removed                 // closing a long
               = cost_removed - proceeds                 // closing a short
cost_basis    -= cost_removed
```

- Floor division leaves sub-unit dust in the remaining `cost_basis`, so a final close removes exactly what is left and lifetime realized PnL reconciles to the quote. The rounding rule is part of the protocol: the settlement proof recomputes it identically ([10](./10-settlement-pq.md)).
- Realized PnL posts to `realized_cash` in the vault in the same batch as the fill ([03](./03-collateral-vault.md)). It is withdrawable only once that batch is settled.
- A **partial close never resets entry price** to the fill price. Treating a trim as a fresh position is the classic netting bug; this schema forbids it.

### Worked examples

```text
Open:    buy 2.0 @ 100            → long 2.0, entry 100, cost_basis 200
Add:     buy 1.0 @ 110            → long 3.0, entry 310/3 ≈ 103.33, cost_basis 310
Trim:    sell 1.5 @ 120           → long 1.5, entry still ≈ 103.33,
                                    cost_removed = 310 * 1.5/3 = 155
                                    realized = 180 - 155 = +25
Flip:    (from long 1.5, entry ≈103.33, cost_basis 155)
         sell 2.5 @ 90            → realized on 1.5 = 135 - 155 = -20, old long gone
                                    new short 1.0 @ 90, entry 90, cost_basis 90
```

One fill (the flip) produces two postings: a close of 1.5 realizing −20, and an open of 1.0 short. Neither half is optional, and the batch must show both.

### Rules that fall out of netting

- **Reduce-only** fills stop at flat. The matcher caps their size at the current position; the excess never becomes the residual half of a flip.
- **Liquidation** fills only decrease or close (size is capped at the position, [09](./09-funding-liquidations.md)). A liquidation never flips the liquidated account into a new position. The liquidation fee/penalty is a vault posting on top of the fill, not part of PnL math.
- **Funding** is a cash posting between longs and shorts ([09](./09-funding-liquidations.md)). It changes `realized_cash`, never `size`, `entry_price`, or `cost_basis`.
- **Fees** (maker, taker, liquidation) are cash postings. They also never change size or entry.
- **Flip pre-check:** an order whose fills could flip the account must pass risk at accept time for the residual exposure beyond flat, and lock margin for it. A fill must never create an unbacked residual position.

---

## Margin lock lifecycle

Position margin is owned by risk ([05](./05-risk-margin.md)); this chapter only fixes when locks move. Postings themselves are in [03](./03-collateral-vault.md).

```text
Rest (maker):        lock set aside for the full remaining size at the order price
Fill (maker):        lock converts to position margin in proportion to filled qty;
                     the unfilled remainder keeps its lock
Fill (taker):        lock taken at accept is consumed per fill
Increase:            position margin recomputed by risk on the new size/notional
Decrease / close:    risk recomputes margin on the remaining size; the difference
                     is released to free equity. A closing fill never takes new lock
Flip:                old position margin released; residual open locks its own margin
Cancel / expire:     unused lock returns to free equity (no PnL realized)
Amend size down:     excess lock returns; amend up/price: lock rechecked in full
```

A resting order's lock is worst-case: it must cover the position if the whole remainder fills. That is what makes a resting order safe for the counterparty who fills against it.

---

## Live positions vs settled positions

Matching is off-chain and settles in proven batches ([10](./10-settlement-pq.md)), so positions exist twice:

| State | Meaning |
| --- | --- |
| **Live (unsettled)** | After applying matched fills to the last settled position. This is what margin, PnL display, and liquidation checks read for trading |
| **Settled** | The position under the last accepted STARK root. This is what withdrawals and forced exit read |

- Applying fills is a pure function: `new_position = netting(old_position, fill)`. The batch proof recomputes exactly this transition from `prev_root` plus the batch's fills, fees, and funding ([10](./10-settlement-pq.md)).
- `last_applied_seq` makes application idempotent and ordered: a fill is applied to a position once, in per-market sequence order. A batch replay cannot double-apply a fill.
- If a batch proof is rejected, the settled position does not move. The live overlay may be rebuilt from the last settled position plus still-valid unsettled fills; it may not rewrite settled history.
- If batches stop, forced exit values the **settled** position at the last committed valid mark ([03](./03-collateral-vault.md), [16](./16-forced-exit.md)). Unsettled fills that never entered an accepted batch are not paid out.

---

## Commitments & privacy

A position's canonical on-chain form is a commitment; the fields above are the witness that opens it:

```text
commitment = H(
  account_id,
  market_id,
  side,
  size,
  entry_price / cost_basis,
  margin,
  nonce,
  version                 // increments on every update to this position
)
```

- **Exact `H` and field encoding are open decision #3** in [`../ARCHITECTURE.md`](../ARCHITECTURE.md) — which STARK-friendly hash, fixed-point scales, and endianness. This chapter fixes *what* is committed; the hash choice does not change any netting rule.
- **Phased privacy.** Settlement comes first: the initial batch circuit keeps position fields in the witness while the accepted root binds the resulting balances ([10](./10-settlement-pq.md)). The privacy phase (P3) hides size, side, exact margin, and entry behind the commitment and proves each transition instead. It implements the netting rules in this chapter — it does not get different position math. Full public/hidden split, transition proofs, and residual CLOB leakage are in [17](./17-position-privacy.md).
- **Public minimum:** commitment id, market, update sequence, and the fee postings the vault must account for. Size, side, entry, and margin are private-phase fields.
- **The user always sees their own position in full.** Privacy hides positions from the public and from other traders, not from their owner. The account's own fill history is enough to reconstruct every field above.
- Position witness data (fields + nonce) is private user data: it is not broadcast, and nonces/seeds are never logged ([02](./02-accounts-auth.md) secrets rules apply).

---

## Invariants

1. At most one nonzero position per `(account_id, market_id)`; flat means no record.
2. For any order, sum of fill sizes never exceeds its accepted size; `remaining = size - filled_qty` while live.
3. `client_order_id` replays return the original order. No second lock, fill, or position change.
4. Entry price changes only when a position opens, increases, or flips open. A partial close leaves entry and the surviving `cost_basis` share intact.
5. Realized PnL is created only by the closing portion of a fill, against the pre-fill entry. A flip realizes PnL on the closed part only.
6. Reduce-only and liquidation fills never increase a position and never flip it.
7. Fees and funding move cash only. Neither changes size, entry, or `cost_basis`.
8. Every position change is applied from a `Fill` (funding excepted, cash only). No fill, no change — regardless of matcher, keeper, or UI state.
9. `cost_basis` is integer-exact; a full close zeroes it exactly, and lifetime realized PnL reconciles with proceeds minus opening cost.
10. Settled position = replay of accepted batches from the previous root. Unsettled fills change live margin and display, never withdrawable equity.
11. Each fill applies once per position, in sequence order (`last_applied_seq`).
12. The commitment binds every position field; changing any field, or the version, changes the commitment.

---

## Related

- Matching, priority, bands: [07 — CLOB matching](./07-clob-matching.md)
- Margin, leverage, liquidation test: [05 — Risk & margin](./05-risk-margin.md)
- Marks: [04 — Oracle & marks](./04-oracle-marks.md), [13 — Pragma feeds](./13-pragma-feeds.md)
- Vault postings for rest/fill/cancel: [03 — Collateral & vault](./03-collateral-vault.md)
- Funding settlement and liquidation fills: [09 — Funding & liquidations](./09-funding-liquidations.md)
- Session authorization and idempotency: [02 — Accounts & auth](./02-accounts-auth.md)
- Batch proof of position transitions: [10 — Settlement & PQ L1](./10-settlement-pq.md), [15 — Batch proof statement](./15-batch-proof.md)
- Forced exit of settled positions: [16](./16-forced-exit.md)
- Position privacy: [17](./17-position-privacy.md)
