# 08 — Orders & positions

## Role

Canonical objects every matching mode writes into. If AMM and CLOB invent different position schemas, migration dies.

## Order

```text
Order {
  order_id
  account_id
  market_id
  side            // buy | sell
  type            // market | limit | trigger
  size
  price           // limit / trigger ref
  tif             // GTC | IOC | FOK | ...
  reduce_only
  post_only       // CLOB: reject if the order would take
  expire_ts       // optional; sweep cancels and unlocks margin
  leverage / margin_mode
  status          // open | partial | filled | cancelled | rejected
  source_pref     // pool | book | auto   (hybrid)
  created_ts
}
```

### Behavior by phase

| Type | Phase A (AMM) | Phase C (CLOB) |
| --- | --- | --- |
| Market | Fill vs pool at quote | Walk book |
| Limit | Optional synthetic (wait for mark) | Rest on book |
| Trigger | Keeper fires when mark crosses | Keeper / onchain trigger → book/market |

## Position

```text
Position {
  position_id / commitment
  account_id
  market_id
  side              // long | short
  size
  entry_price       // size-weighted
  margin
  unrealized_pnl    // derived from mark
  liquidation_price // derived
  updated_ts
}
```

Privacy phase may store **commitment** onchain and keep size/side/margin in witness / offchain — same logical fields.

## Fill (universal)

```text
Fill {
  fill_id
  order_id?
  account_id
  market_id
  side
  size
  price
  fee
  source          // pool | book | liquidation | funding_settle
  maker_order     // book fills
  taker_order
  maker_fee
  taker_fee
  seq             // per-market book sequence
  ts
}
```

**Law:** vault + risk + position store only apply state from `Fill` (and explicit deposit/withdraw/funding events). They do not special-case AMM internals.

## Netting

One net position per `(account, market)` unless we explicitly support hedges later. Partial closes reduce size and realize PnL proportionally.
