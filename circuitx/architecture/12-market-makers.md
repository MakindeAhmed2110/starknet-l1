# 12 — Market makers

## Role

On the CLOB, liquidity is **other accounts**, not a shared pool. Market makers are the accounts that keep two-sided quotes on the book so takers can trade without waiting for a natural counterparty.

They use the same vault, risk, and order path as any trader. They do not get a private matcher, a better fill price rule, or the right to settle off-ledger.

Phase A liquidity is the pool. Phase B mixes makers and the pool. Phase C expects makers (plus insurance) to carry the book. See [01](./01-market-models.md) and [07](./07-clob-matching.md).

## Who can make

Any account that can post a limit may rest liquidity. A **designated** or **professional** market maker is an account the venue recognizes for quoting programs: fee tier, rebate, and optional quoting expectations.

```text
Retail maker     posts limits when they want; no duty to quote
Market maker     posts and refreshes two-sided quotes; inventory managed
Backstop maker   insurance / protocol account used when the book is too thin to liquidate
```

Recognition is an account flag and a fee schedule. It is not a bypass of margin.

## What a maker posts

A quote is one or more resting limits:

```text
Quote {
  market_id
  bid_price, bid_size
  ask_price, ask_size
  tif: GTC or short expiry
  post_only: true          // default for quoting; avoid paying taker by accident
  client_quote_id
}
```

Makers refresh by cancel + replace, or by amend. Price changes lose time priority. Size decreases keep it.

A healthy quote sits near the mark, inside the band, with a spread the maker chooses. The protocol does not set the maker’s spread. It sets tick, lot, band, and fees.

```text
        mark
         │
   bid ←─┼─→ ask
         │
   spread = ask - bid
```

If the maker’s bid would cross the best ask, `post_only` rejects it. Without `post_only`, the quote takes and pays taker fees.

## Inventory

A maker’s inventory is the net position on that market, plus resting size that can become position.

```text
inventory     = signed position size (long positive, short negative)
resting_bid   = open buy size
resting_ask   = open sell size
worst_long    = inventory + resting_bid
worst_short   = inventory - resting_ask
```

Risk checks the worst case, not only the filled position. A maker cannot rest more bid size than margin can support if those bids fill.

As inventory grows long, a rational maker lowers bids, widens, or lifts asks so flow reduces the position. That is maker policy, offchain in the quoting bot. The chain only enforces margin, bands, and priority.

Hard protocol limits still apply: max leverage, max position notional, OI caps, and reduce-only when the market is in reduce-only mode.

## Margin for makers

```text
locked = position margin
       + margin for resting bids and asks (worst-case fill)
       + fee buffer
```

Both sides can rest at once. Lock both, unless the implementation proves the two sides cannot both increase risk (for example one side is reduce-only). Default: lock both resting notionals.

Funding, mark moves, and losses change free equity. If locks plus maintenance margin no longer fit, the matcher or a risk sweep cancels rests the account cannot back, oldest or largest first — pick one rule in implementation and keep it. Suggested: cancel largest notional rests first so the account returns inside margin with fewer cancels.

Makers need free equity for adverse selection. A fill against a maker is often the maker being wrong for a moment. Margin must survive that, not only the initial quote.

## Quoting loop (maker side)

The bot is not protocol state. The expected loop:

```text
1. Read mark, book, own inventory, own rests
2. Compute fair ≈ mark + inventory skew + funding skew
3. Place bid/ask around fair, size from remaining margin and inventory caps
4. On fill: update inventory, requote
5. On mark jump or halt: cancel-all, wait, then requote
6. On disconnect / heartbeat miss: cancel-all (maker or venue dead-man switch)
```

**Dead-man switch.** If a designated maker enables it, missing heartbeats for `dead_man_ms` cancels that account’s rests on the configured markets. Stale quotes are worse than an empty book for a moment.

## Fees and incentives

| Flow | Typical treatment |
| --- | --- |
| Maker fill | Lower fee, zero, or rebate |
| Taker fill | Higher fee |
| Designated maker meeting quote rules | Better maker rate / rebate tier |
| Rebate funding | From taker fees, not from unbacked vault credit |

Optional quoting program (Phase C, per market):

```text
qualify if, over a window:
  two-sided quotes present for >= min_uptime
  spread <= max_spread
  size on each side >= min_size
  quotes inside mark band
```

Rewards, if any, are paid from the fee pool on a published schedule. Failure to qualify only loses the tier. It does not cancel the account’s right to trade.

Do not pay makers for resting size that never quotes near the mark. Uptime far from the touch is not liquidity.

## Adverse selection and picking off

Makers lose when informed flow hits stale quotes. Protocol tools that limit that without giving makers a special match:

- Mark bands so fills cannot print far from a fresh mark
- Halt when mark is stale, so makers are not filled on a dead feed
- Dead-man cancel so a crashed bot does not leave quotes up
- Post-only so a refresh does not accidentally take

Makers still bear inventory and gap risk. That is the job. The pool in Phase A warehouses that risk instead; Phase C moves it onto maker accounts.

## Interaction with takers

Takers consume the best prices first. A maker at the touch with earlier time priority fills before a later maker at the same price.

A taker market order walks levels. One order can fill against many makers. Each maker fill is independent for fees and positions.

Large taker size moves the traded price through the book. That is slippage. The taker’s limit or market policy bounds how far the walk may go. Bands bound how far from mark a print may land.

## Interaction with liquidations

Liquidation orders take liquidity. Makers resting near the mark are the first absorbers.

```text
liquidated account’s close
  → IOC / market against the book
  → makers fill at their resting prices
  → if remaining size cannot fill inside the liq band
       → insurance / backstop
```

Makers are not forced to quote during a liquidation. If they pull quotes, the book thins and the backstop matters more. Designated-maker programs may require quotes to stay up through normal volatility; they still cannot be filled without margin.

Liquidation fills pay the liquidation fee path. A maker filled by a liquidation is still a maker on that print unless the backstop is the counterparty under auction rules.

## Interaction with the pool (Phase B)

While hybrid routing is on:

```text
taker order
  → fill against maker quotes inside the band, if price and size are there
  → remainder may fill against the pool
```

Makers compete with the pool quote. If the pool is tighter than the book, hybrid policy must say which wins. Default: **best executable price for the taker**, book preferred on a tie, pool only for remainder or when the book is empty inside the band.

As a market graduates, pool spreads widen so makers are the better quote. See [11](./11-migration-path.md).

## Market maker account controls

| Control | Purpose |
| --- | --- |
| Session key scoped to quote / cancel | Bot trades without withdraw rights. Grant rules are in [02](./02-accounts-auth.md) |
| Per-market size and notional caps | Contain a bad bot |
| Cancel-all | Human or dead-man exit |
| Withdraw delay vs open risk | Cannot pull margin that backs rests |
| STP | Maker’s own taker flow does not fill its own quotes |

Session keys never authorize withdrawals. Same rule as [02](./02-accounts-auth.md).

## Risks makers create for the venue

| Risk | Bound |
| --- | --- |
| Quote stuffing / spam | Rate limits, min size, cancel limits |
| Layering then cancel | Rate limits; no priority reward for fleeting size |
| One maker dominates a thin book | OI / position caps; not a ban on success |
| Maker insolvency after a gap | Margin, liquidation of the maker, insurance |
| Coordinated pull of liquidity | Insurance backstop; halt if book cannot support liq |

The venue does not guarantee a two-sided book. It guarantees that whatever rests is margined and matched by the published rules.

## Bootstrap

New markets, especially stocks and TradFi, may have no makers on day one. Those markets stay on peer-to-pool AMM until maker depth exists, or run hybrid with the pool as backstop.

A market switches to `clob_only` only when:

- maker depth has been present through a defined window, or the operator accepts a thinner book
- liquidations have a tested book + backstop path
- the pool is no longer required for ordinary size

## Invariants

1. A market maker fill obeys the same price-time rules as any other fill.
2. Resting maker size is margined for the fill that would result.
3. Maker rebates do not create collateral.
4. Designated status does not change match priority.
5. Session quoting keys cannot withdraw.
6. When a maker cannot support a rest, the rest is cancelled rather than filled into negative free equity without a liquidation path.

## Related

- Matching rules: [07 — CLOB matching](./07-clob-matching.md)
- Margin: [05](./05-risk-margin.md)
- Liquidations: [09](./09-funding-liquidations.md)
- Hybrid routing: [01](./01-market-models.md)
