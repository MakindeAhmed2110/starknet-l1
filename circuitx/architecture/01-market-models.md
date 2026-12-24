# 01 — Market models

## The problem

Perps need three things that fight each other early on:

1. **Liquidity** before natural makers show up
2. **Fair marks** so PnL and liquidations are not fiction
3. **Transparent price discovery** once volume exists

CircuitX does not solve that with a pool. The starting venue is an **off-chain central limit order book**, with matching authority proven in STARK batches and custody on Starknet L1. See [07](./07-clob-matching.md) and [10](./10-settlement-pq.md).

## Starting model: off-chain CLOB

Makers rest bids and asks. Takers cross them. The matcher applies price-time priority and emits `Fill` events. Vault, risk, and positions consume only those fills ([08](./08-orders-positions.md)).

```text
Maker posts bid/ask ──► off-chain book
Taker crosses ────────► matcher (price-time)
                      │
                      ▼
              fill events → positions → vault
                      │
                      ▼
              STARK batch → accepted root
                      │
                      ▼
              marks still from oracle (PnL / liq / funding)
```

| Concern | Who decides |
| --- | --- |
| Trade price | Book. Fill prints at the resting order’s price |
| Mark / liq / funding | Oracle + risk. Last trade is display only |
| Settlement of balances | Proven batch, then Starknet L1 custody |
| Who provides liquidity | Other accounts, especially market makers ([12](./12-market-makers.md)) |

A CLOB does **not** replace the oracle. It replaces a dealer or pool as the execution venue.

## What “fully onchain” means here

L1 is a lean hold-and-move-assets layer. Order traffic stays off L1.

- Matching **authority** is proven: a fill that could not have been produced by the published rules is invalid.
- The dense book is not stored in L1 slots.
- Balances after a match become settled only when the batch proof is accepted.
- Deposits, withdrawals, and forced exits use account authorization, not a session key.

This is the same shape as a Lighter-style exchange, anchored to Starknet L1 instead of Ethereum. Hash-based signatures are large, so the account signs grants and custody on L1, and thousands of matches compress into one proven batch.

## Asset classes

The product surface is crypto, stocks, and TradFi. They share one book schema, one vault, and one settlement path. They do **not** share one clock.

| Class | Clock | Feed | Notes |
| --- | --- | --- | --- |
| **Crypto** | Continuous | Pragma median, with CircuitX checks ([13](./13-pragma-feeds.md)) | 24/7 marks, funding, and liquidations |
| **Stocks** | Exchange session | Named session feed. Pragma’s listed set is crypto | Open, halt, close, overnight gap. See [14](./14-stocks-tradfi-sessions.md) |
| **TradFi** (indices, FX, commodities, rates, as listed) | The instrument’s own session calendar | Named session feed for that instrument | Same session rules as stocks, with that market’s calendar |

A Friday close is not a Saturday print. Session markets do not invent a crypto-style continuous mark while the underlying is closed.

## Liquidity without makers

A market with no makers has an empty book. That is not a reason to fall back to a pool.

| State | What the venue does |
| --- | --- |
| No makers, no depth | Do not list, or list reduce-only / halt new risk |
| Thin book inside the band | Market orders partial-fill or cancel. Limits may rest |
| Liquidation the book cannot absorb | Remainder goes to insurance backstop ([09](./09-funding-liquidations.md)) |
| Designated makers arrive | Ordinary matching. Fee tiers do not change priority |

Bootstrap is maker depth, OI caps, and a tested backstop. It is not a peer-to-pool AMM.

## Non-goals

- A shared protocol pool as the day-one counterparty
- Hybrid routing that fills the remainder against a pool
- Letting last-trade print become the liquidation mark
- Separate vaults per asset class
- Treating a closed stock session as a live crypto market

## Related

- Matching: [07](./07-clob-matching.md)
- Market makers: [12](./12-market-makers.md)
- Sessions: [14](./14-stocks-tradfi-sessions.md)
- Current-rails to native PQ path: [11](./11-migration-path.md)
- Retired AMM chapter: [06](./06-amm-pool.md)
