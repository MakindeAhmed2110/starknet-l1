# 07 — CLOB matching

## Role

A **central limit order book** is the execution venue. Makers rest bids and asks. Takers cross them. The matcher applies **price-time priority** and emits `Fill` events. Vault, risk, positions, and settlement consume those fills.

Price discovery lives in the book. Liquidation marks, funding, and PnL still come from the oracle. Settlement still ends on Starknet L1 under post-quantum authorization.

## What matching authority means

Matching **authority** is proven, even though the book is off-chain:

- Resting orders and their status are protocol state, not an operator spreadsheet.
- A match is valid only if it obeys price-time, tick, lot, band, and margin rules.
- Balances after a match are vault / position state that settlement can prove.

It does **not** require every price level to occupy a Starknet L1 storage slot. L1 is a lean settlement layer. The dense book stays off L1. The logical rules below stay the same whoever hosts the matcher.

The operator book is not balance authority. A fill becomes settled only when its batch proof is accepted. See [10](./10-settlement-pq.md).

## Actors

| Actor | What they do | Who pays |
| --- | --- | --- |
| **Maker** | Posts a bid or ask that rests | Maker fee, or a rebate if the fee schedule says so |
| **Taker** | Crosses resting liquidity | Taker fee |
| **Market maker** | Professional maker with two-sided quotes, inventory limits, and usually better fee terms | Same account model as any trader; see [12](./12-market-makers.md) |
| **Keeper** | Triggers stops, liquidations, and time-based expiry | Protocol / liquidator reward where defined |
| **Matcher** | Walks the book and writes fills | Protocol logic, not a discretionary dealer |

A market maker is still a maker or a taker on each fill. There is no privileged matching path.

## Book shape

One book per `market_id`. Bids and asks are separate sides.

```text
Asks (sell)     price ascending (best ask = lowest)
  105.2 | 3.0     queue: A3, A4
  105.0 | 1.2     queue: A1, A2
  ───────────── mid = (best bid + best ask) / 2
  104.8 | 2.0     queue: B2, B5
  104.5 | 5.5     queue: B1
Bids (buy)      price descending (best bid = highest)

Each level: price → FIFO queue of resting orders
```

```text
RestingOrder {
  order_id
  account_id
  market_id
  side              // buy | sell
  price             // on tick
  remaining         // open size
  original_size
  tif               // GTC | IOC | FOK | post_only | ...
  reduce_only
  post_only
  seq               // book sequence at accept time; time priority
  margin_lock_id
  status            // open | partial | filled | cancelled | expired
}
```

Tick and lot come from market config. A price off tick, or a size off lot, is rejected before it touches the book.

### Spread, mid, last

| Field | Definition | Used for |
| --- | --- | --- |
| **Best bid / best ask** | Top of each side | Matching, display |
| **Mid** | Average of best bid and best ask when both exist | Display, optional funding input with clamps |
| **Spread** | Best ask − best bid | Display, maker health |
| **Last** | Price of the most recent fill | Display only |
| **Mark** | Oracle mark | PnL, funding, liquidation, bands |

Last trade is never the liquidation price.

## Priority

1. **Price** — a buy matches the lowest ask first. A sell matches the highest bid first.
2. **Time** — at the same price, the order that rested earlier (`seq` / arrival) fills first.
3. **No size priority.** A large order does not jump a small order at the same price.

Cancel removes the order and frees its place. A size decrease on amend keeps time priority. A price change, or a size increase, loses time priority and is treated as cancel + new rest (see Amend).

## Order types on the book

| Type | Crossing | Remainder |
| --- | --- | --- |
| **Market** | Walks the book until filled or empty | Reject leftover, or partial-fill then cancel remainder (`IOC` semantics) |
| **Limit** | Matches while the limit price crosses | Rests at the limit if `GTC` |
| **IOC** (immediate or cancel) | Matches what it can | Cancels remainder; does not rest |
| **FOK** (fill or kill) | Must fill entirely at acceptable prices | If not fully fillable, reject with no fills |
| **Post-only** | Must not take | If it would cross, reject (or cancel) instead of filling as taker |
| **Reduce-only** | May only shrink the account’s position | Rejected if it would open or flip beyond flat |
| **Trigger / stop** | Inactive until mark (or last, if a market explicitly uses last) crosses the trigger | Then becomes market or limit and follows that path |

Default time-in-force for a resting limit is `GTC` until cancelled, expired by market policy, or cancelled by risk (margin, halt, band breach).

## Match path

Every incoming order runs the same pipeline.

```text
1. Decode + auth (session for trade intents; fund auth is separate)
2. Market open? halt / reduce-only / post-only-only flags
3. Tick, lot, size bounds, leverage cap
4. Band check vs mark (see Price bands)
5. Risk: lock IM for the size that may rest or fill
     fail → reject, no book write
6. Self-trade check against the same account’s resting orders
7. Match loop (below)
8. Remainder policy (rest / cancel / reject)
9. Release unused lock; lock remainder if it rests
10. Emit Fill(s), OrderUpdate, BookDelta
```

### Match loop

```text
size_left = order.size
fills     = []

while size_left > 0:
    head = best opposite resting order
    if head is missing: break
    if order is limit and head.price does not cross order.price: break
    if head fails risk re-check (maker margin gone): cancel head, continue
    if self-trade and prevention applies: apply STP policy, continue

    qty   = min(size_left, head.remaining)
    price = head.price          // resting order sets the trade price

    fills.append(Fill {
      maker_order: head.order_id,
      taker_order: order.order_id,
      market, side (taker), size: qty, price,
      source: book
    })

    head.remaining -= qty
    size_left      -= qty
    if head.remaining == 0: remove head from level

apply fills through risk + vault + positions
```

**Trade price is the resting order’s price.** The taker receives price improvement when the book is better than the taker’s limit. A buy limited at 105.2 that hits a resting ask at 105.0 fills at 105.0.

Market orders have no limit price. They still fill at resting prices, level by level, until size is done or the book is empty. A market buy walks asks from the lowest price up. A market sell walks bids from the highest price down.

### Worked example

Book before:

```text
asks: 105.0 × 1.2 (A1 then A2: 0.7 + 0.5), 105.2 × 3.0
bids: 104.8 × 2.0, 104.5 × 5.5
```

Taker sends a buy limit, size 2.0, limit 105.2.

```text
fill 0.7 @ 105.0 against A1
fill 0.5 @ 105.0 against A2
fill 0.8 @ 105.2 against the 3.0 ask
size_left = 0
```

The 105.2 level keeps the rest of its size. Time priority at 105.0 consumed A1 before A2.

If the same buy were size 6.0 and `GTC`, the unfilled 4.0 would rest as a bid at 105.2 only if 105.2 does not cross remaining asks — after the walk, if asks still sit at or below 105.2, it keeps matching; if nothing crosses, it rests.

### Partial fills

A resting order may fill in pieces. Each piece is its own `Fill` with the same `maker_order`. `remaining` is the open size. Status becomes `partial` until `remaining == 0` (`filled`) or the rest is cancelled.

Position size and margin update per fill, not only when the parent order is done.

## Remainder and reject rules

| Situation | Result |
| --- | --- |
| Limit `GTC` with leftover that does not cross | Rest leftover; lock margin for leftover |
| `IOC` leftover | Cancel leftover; unlock unused margin |
| `FOK` cannot fill full size | Reject; no fills; no rest |
| `post_only` would cross | Reject (default) so makers do not accidentally take |
| Market leftover | Cancel leftover (`IOC`). Do not rest a market order |
| Fill would breach band | Do not print that fill. Stop the walk. Remainder follows TIF |
| Risk fails mid-walk for taker | Stop. Already-matched fills stay. Remainder cancels unless it can rest under remaining margin |
| Maker fails risk at match time | Cancel that resting order; continue to the next |

Fills already applied are not rolled back because a later level failed. The match loop is ordered, so earlier fills are valid on their own.

## Amend, cancel, expire

**Cancel** — account (or session with cancel rights) removes its own order. Margin lock for the unfilled remainder returns to free equity, subject to position margin already used by prior partial fills.

**Cancel-all** — one account, one market or all markets. Used by makers on disconnect and by halt paths.

**Amend size down** — remaining decreases. Time priority stays. Excess lock returns.

**Amend size up or change price** — cancel the old rest and insert a new order. New `seq`. Loses queue position. Avoid silent priority theft.

**Expiry** — optional `expire_ts` or market max rest time. Keeper or onchain sweep cancels expired orders and unlocks margin.

Mass cancel on halt does not realize PnL. It only removes resting risk.

## Self-trade prevention

A match where maker and taker are the same `account_id` is a self-trade. Default policy: **cancel resting** (cancel the maker order, do not fill it, continue matching against others).

Alternatives a market may set: reject the incoming order, or decrement both sides without a fill. The chosen policy is market config, not matcher discretion.

Sub-accounts, if introduced later, need an explicit STP group. Until then, STP is per `account_id`.

## Margin while resting

A resting limit locks margin for the open size at the order’s price and the account’s leverage, plus a fee buffer.

```text
lock ≈ remaining * price * im_rate + fee_buffer
```

Reduce-only rests lock only what the close needs, and may lock nothing extra if the position margin already covers the close. Exact lock math stays in risk ([05](./05-risk-margin.md)); the book only records the lock id and refuses to rest if risk refuses the lock.

On fill, the lock converts into position margin. On cancel, the unused lock returns to free equity.

A maker whose free equity falls (funding, loss, withdrawal attempt) can become unable to support a rest. Periodic risk, and the check at match time, cancel rests the account can no longer back.

Withdrawals freeze against free equity **after** resting locks and position margin. An open book is not withdrawable collateral.

## Fees

Charged per fill, in collateral units.

```text
notional = fill.size * fill.price
maker_fee = notional * maker_rate     // may be negative = rebate
taker_fee = notional * taker_rate
```

Fees post to the vault on the fill. Maker rebates are paid from taker fees / fee pool, never by minting unbacked equity.

Fee tiers (volume, maker share) may change rates later. They must not change priority or who is allowed to rest.

Liquidation fills use the liquidation fee schedule ([09](./09-funding-liquidations.md)), not the ordinary taker rate, unless a market says otherwise.

## Price bands and circuit breakers

The book may quote away from the mark. Matching may not print a fill far from it.

```text
band_low  = mark * (1 - band_bps / 10_000)
band_high = mark * (1 + band_bps / 10_000)
```

- A limit outside the band may rest (policy) but cannot fill outside the band.
- Default: reject a new order whose limit is outside a wider hard band, so the book does not fill with unreachable prices.
- If best bid or best ask sits outside the band, crossing pauses for that side until mark or quotes return inside.
- If mark is stale or deviant, the market goes halt or reduce-only. New risk stops. Cancels stay allowed.
- A fast mark move can trip a breaker: pause matching for `breaker_ms`, then reopen if mark is healthy.

Bands protect makers from stale quotes being picked off only insofar as the protocol chooses to cancel breached rests. Default on band breach: leave rests, block fills outside the band. A stricter market may cancel rests outside the band on mark update.

## Sequencing

Every book mutation takes the next `seq` for that market: accept, fill slice, cancel, amend, expire, halt cancel.

Indexers, proofs, and replay use `seq` order. Two matches on the same market are not concurrent in the logical book. Parallelism across markets is fine.

The off-chain book assigns `seq` the same way a later verified host would, so replay and proofs do not need a new fill schema.

## Liquidations on the book

When risk marks an account liquidatable:

```text
1. Cancel that account’s resting orders on the affected markets (free locks, stop adding risk)
2. Build a reduce / close order, usually market or IOC, reduce-only
3. Match against the book with liquidation fee / penalty rules
4. If the book cannot absorb the size inside the liq band:
     partial fill what the book can take
     remainder goes to insurance backstop / auction
5. Emit Fill(source=liquidation) or Fill(source=book) with a liquidation flag — pick one in implementation and keep it
```

Liquidation orders do not rest. They take liquidity. Makers are the usual counterparties. See [09](./09-funding-liquidations.md) and [12](./12-market-makers.md).

Insurance and a backstop account cover what the book cannot. There is no pool absorber.

## Triggers and keepers

Stop and take-profit orders sit in a trigger store, off the live book, until the trigger condition holds.

```text
mark crosses trigger → activate → submit as market or limit → normal match path
```

Keepers may submit the activation. The matcher still decides the fill. A keeper cannot invent a price.

If mark is invalid, triggers do not fire.

## Market data the matcher must publish

```text
Fill {
  fill_id, seq, market_id,
  maker_order, taker_order,
  maker_account, taker_account,
  taker_side, size, price,
  maker_fee, taker_fee,
  source: book,
  liquidation: bool,
  ts
}

BookDelta { market_id, seq, bids[], asks[], best_bid, best_ask, ts }
OrderUpdate { order_id, status, remaining, seq }
```

L2 / UI books are projections of these events. They are not a second matching engine.

After the privacy phase, the public tape drops `maker_account` and `taker_account`. The witness still carries them so netting and self-trade prevention can be proved. See [17](./17-position-privacy.md).

Depth snapshots are convenience. The event log plus the order store is the authority.

## Failure and halt

| Condition | Matching |
| --- | --- |
| Mark stale / deviant | Halt new risk; cancels allowed |
| Settlement / L1 path down past policy | Halt or reduce-only; no silent off-ledger matching as truth |
| Insurance below floor | Reduce-only or halt increases |
| Book empty | Market orders partial or reject; limits may still rest |
| Account liquidatable | Cancel rests, then liquidate |

A halted market still lets users cancel. It does not let them open risk.

## Deployment sketch

| Path | Book | Matching | L1 |
| --- | --- | --- | --- |
| Starting design | Off-chain | Operator matcher, published rules | Batched settlement toward L1 |
| Proven batch | Orders in, fills out | STARK proof that fills followed this spec | Proof / root toward L1 |
| Native PQ path | Same book | Same proof | Custody, deposits, withdrawals under PQ auth |

Whatever the host, a fill that could not have been produced by this spec is invalid.

## Invariants

1. A fill’s price equals the resting order’s price.
2. At a price level, earlier `seq` fills before later `seq`.
3. Better price fills before worse price.
4. Sum of fill sizes for an order never exceeds its accepted size.
5. Resting size is backed by a margin lock or an explicit reduce-only exception.
6. Vault postings exist for every fill’s margin, PnL realization, and fees.
7. Self-trades do not print under the configured STP policy.
8. Fills outside the mark band do not print while bands are enforced.
9. Cancel of a resting order does not change anyone else’s queue order except by removing that order.
10. Matching mode does not fork the position or equity schema ([08](./08-orders-positions.md)).

## Related

- Market makers, quoting, incentives: [12 — Market makers](./12-market-makers.md)
- Orders and the shared fill schema: [08](./08-orders-positions.md)
- Margin locks: [05](./05-risk-margin.md), [03](./03-collateral-vault.md)
- Marks and bands: [04](./04-oracle-marks.md)
- Current rails to native PQ custody: [11](./11-migration-path.md)
- Stock and TradFi session clocks: [14](./14-stocks-tradfi-sessions.md)
- Position privacy and the public tape: [17](./17-position-privacy.md)
- Batch proof of matching: [15](./15-batch-proof.md)
