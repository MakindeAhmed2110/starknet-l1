# 06 — AMM pool (retired)

## Decision

CircuitX does **not** start as a peer-to-pool AMM, and it does not run a hybrid book-plus-pool router.

The starting venue is the off-chain CLOB in [07](./07-clob-matching.md), with STARK settlement in [10](./10-settlement-pq.md). Liquidity is other accounts, documented in [12](./12-market-makers.md). The market-model decision is in [01](./01-market-models.md).

This file stays so old links do not silently describe a plan that was dropped. Nothing in the vault, risk, positions, funding, or matching chapters should emit or consume `source: pool`.

## Why the pool was dropped

1. **L1 is a lean settlement layer.** Order traffic and pool inventory do not belong on Starknet L1.
2. **PQ signatures are large.** Signing every order on L1 is too costly. Session keys sign orders. The account signs grants and custody. A pool does not remove that split.
3. **A pool warehouses gap and inventory risk on the protocol.** Stock and TradFi gaps make that worse. Makers, margin, insurance, and a backstop are the bound, not an unbounded protocol inventory.
4. **One fill schema.** Vault and positions already apply book fills. A second execution surface would fork netting, locks, and proofs.

## What replaced each AMM job

| Old AMM job | Now |
| --- | --- |
| Quote from mark ± spread | Resting maker quotes, bounded by mark bands |
| Pool inventory / skew | Maker inventory, per account, worst-case locked |
| Fill against the pool | Price-time match against the book |
| LP shares | Not part of the starting venue |
| `Fill { source: pool }` | `Fill { source: book }`. Liquidations set `liquidation: true` |
| Hybrid remainder fill | Remainder follows time-in-force. It does not fill a pool |

## Bootstrap

A new market, especially stocks or TradFi, may have no makers on day one. It stays unlisted, halted, or reduce-only until maker depth and the liquidation backstop are acceptable. It does not open against a pool.

## Related

- [01 — Market models](./01-market-models.md)
- [07 — CLOB matching](./07-clob-matching.md)
- [12 — Market makers](./12-market-makers.md)
- [11 — Migration path](./11-migration-path.md)
