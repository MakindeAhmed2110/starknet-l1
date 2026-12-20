# CircuitX architecture

Component plans for the first native **post-quantum perpetual DEX** on Starknet.

We do not pretend the venue starts as a full onchain CLOB. The plan is deliberate:

1. **Phase A — peer-to-pool, oracle-based AMM** — trade against a pool priced from marks; ship markets and UX.
2. **Phase B — hybrid** — resting liquidity + pool fallback; shared margin / settlement spine.
3. **Phase C — fully onchain CLOB** — limit book, price-time priority, onchain matching under PQ settlement.

Same product surface. Same vault, risk, and Starknet L1 settlement story. Different matching engines over time.

| Doc | What it covers |
| --- | --- |
| [00 — Overview](./00-overview.md) | System map, layers, trust boundaries |
| [01 — Market models](./01-market-models.md) | Peer-to-pool AMM → hybrid → onchain CLOB |
| [02 — Accounts & auth](./02-accounts-auth.md) | Login, session grants, custody signatures, PQ authorization |
| [03 — Collateral & vault](./03-collateral-vault.md) | Settled vs unsettled buckets, equity, cashflows, forced-exit valuation |
| [04 — Oracle & marks](./04-oracle-marks.md) | Feed choice, validation, mark confirmation, manipulation guards |
| [13 — Pragma data feeds](./13-pragma-feeds.md) | Pragma median, response checks, TWAP, volatility, risk tiers |
| [05 — Risk & margin](./05-risk-margin.md) | Collateral haircuts, IM/MM, leverage, liquidation confirmation |
| [06 — AMM pool](./06-amm-pool.md) | Peer-to-pool liquidity engine (Phase A) |
| [07 — CLOB matching](./07-clob-matching.md) | Book, priority, match loop, bands, fees, liquidations on the book |
| [12 — Market makers](./12-market-makers.md) | Quoting, inventory, margin, incentives, bootstrap |
| [08 — Orders & positions](./08-orders-positions.md) | Order types, commitments, fills |
| [09 — Funding & liquidations](./09-funding-liquidations.md) | Funding rates, partial/full liqs, liq bands, insurance, backstop |
| [10 — Settlement & PQ L1](./10-settlement-pq.md) | Off-chain batches, STARK proofs, deposits, withdrawals, forced exit |
| [11 — Migration path](./11-migration-path.md) | How components rewire without a rewrite |

Parent thesis / summary: [`../README.md`](../README.md), [`../ARCHITECTURE.md`](../ARCHITECTURE.md).
