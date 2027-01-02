# CircuitX architecture

Component plans for the first native **post-quantum perpetual DEX** on Starknet.

Matching starts **off-chain** on a central limit order book. Fills settle in **STARK-proven batches**. Custody exits use **Starknet L1** post-quantum authorization.

The book is not stored on L1. L1 holds and moves assets. A fill is not withdrawable equity until its batch is accepted. If batches stop, users leave from the last accepted root.

Crypto markets run continuously. Stock and TradFi markets follow a session calendar. They share the same vault, risk, fill schema, and settlement path.

| Doc | What it covers |
| --- | --- |
| [00 — Overview](./00-overview.md) | System map, stable spine, trust boundaries |
| [01 — Market models](./01-market-models.md) | Off-chain CLOB, asset classes, why there is no pool |
| [02 — Accounts & auth](./02-accounts-auth.md) | Login, session grants, custody signatures, PQ authorization |
| [03 — Collateral & vault](./03-collateral-vault.md) | Settled vs unsettled buckets, equity, cashflows, forced-exit valuation |
| [04 — Oracle & marks](./04-oracle-marks.md) | Feed choice, validation, mark confirmation, manipulation guards |
| [13 — Pragma data feeds](./13-pragma-feeds.md) | Pragma median, response checks, TWAP, volatility, risk tiers |
| [14 — Stocks & TradFi sessions](./14-stocks-tradfi-sessions.md) | Session clock, gaps, overnight risk, corporate actions |
| [05 — Risk & margin](./05-risk-margin.md) | Collateral haircuts, IM/MM, leverage, liquidation confirmation |
| [06 — AMM pool (retired)](./06-amm-pool.md) | Why the starting venue is not a pool |
| [07 — CLOB matching](./07-clob-matching.md) | Book, priority, match loop, bands, fees, liquidations on the book |
| [12 — Market makers](./12-market-makers.md) | Quoting, inventory, margin, incentives, bootstrap |
| [08 — Orders & positions](./08-orders-positions.md) | Orders, netting, fills, commitments |
| [17 — Position privacy](./17-position-privacy.md) | Public vs hidden fields, private open/close/liquidation, owner view |
| [09 — Funding & liquidations](./09-funding-liquidations.md) | Funding rates, partial/full liqs, liq bands, insurance, backstop |
| [10 — Settlement & PQ L1](./10-settlement-pq.md) | Off-chain batches, STARK proofs, deposits, withdrawals, forced exit |
| [15 — Batch proof statement](./15-batch-proof.md) | What the STARK must show for a batch to become the next accepted root |
| [16 — Forced exit](./16-forced-exit.md) | How a user leaves from the last accepted root when batches stop |
| [11 — Migration path](./11-migration-path.md) | Current rails to native PQ custody, without a trading rewrite |

Parent thesis / summary: [`../README.md`](../README.md), [`../ARCHITECTURE.md`](../ARCHITECTURE.md).
