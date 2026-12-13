# 01 — Market models: AMM → hybrid → CLOB

## The problem

Perps need three things that fight each other early on:

1. **Liquidity** before natural makers show up
2. **Fair marks** so PnL and liquidations are not fiction
3. **Transparent price discovery** once volume exists

CircuitX solves that as a sequence, not a single day-one CLOB fantasy.

## Phase A — Peer-to-pool, oracle-based AMM

Trader does not need a counterparty on the other side of the book. They trade **against a pool**.

```text
                    mark / index (oracle)
                           │
                           ▼
Trader ──order──► AMM engine ──fills──► Pool inventory / skew
                           │
                           ▼
                    Position + vault margin
```

**How price is formed**

- External **index / mark** from oracle adapter
- Pool quote = mark ± spread ± skew (inventory / OI imbalance)
- Size impact grows with trade size vs pool depth / OI caps

**Peer-to-pool means**

- Liquidity is shared inventory (protocol / LP capital), not a named maker
- Asymmetric flow moves pool skew and funding pressure
- Oracle is the spine of “fair” price; the AMM is the execution surface

**Why start here**

- Markets (crypto / stocks / TradFi) can list without waiting for market makers
- UX is simple: market / size / leverage
- Same vault + risk can later feed a CLOB

**Risks we accept (and bound)**

- Oracle latency / manipulation → freshness + deviation guards ([04](./04-oracle-marks.md))
- Adverse selection against the pool → skew, fees, OI caps, LP buffers
- Weaker discovery than a real book → temporary by design

## Phase B — Hybrid

Resting limit liquidity where it exists; pool fills the rest.

```text
Trader order
    │
    ▼
┌───────────────┐     better price / size?
│ Hybrid router │──────────────────────────┐
└───────┬───────┘                          │
        │ yes                              │ no / remainder
        ▼                                  ▼
   CLOB book fill                    AMM pool fill
        │                                  │
        └──────────────┬───────────────────┘
                       ▼
                 unified position + vault
```

Rules of thumb:

- Prefer book prices inside the oracle band
- Reject / clamp fills outside mark deviation
- Attribute each fill: `source = book | pool | mixed`
- One margin model for the whole position

## Phase C — Fully onchain CLOB

Price discovery lives in a **central limit order book** whose resting orders and matches are enforced onchain (under PQ settlement).

```text
Maker posts bid/ask ──► onchain book
Taker crosses ────────► onchain matcher
                      │
                      ▼
              fill events → positions → vault
                      │
                      ▼
              marks still from oracle (PnL / liq / funding)
```

Important split:

| Concern | Who decides |
| --- | --- |
| Trade price | Book (bids/asks, priority) |
| Mark / liq / funding | Oracle + risk (not last trade alone) |
| Settlement of balances | Vault + Starknet L1 |

A CLOB does **not** replace the oracle. It replaces the AMM as the primary **execution** venue.

Match rules, price-time priority, and the fill loop are in [07 — CLOB matching](./07-clob-matching.md). Who supplies the resting size, and how they are margined and paid, is in [12 — Market makers](./12-market-makers.md).

## Comparison

| | Phase A AMM | Phase B hybrid | Phase C CLOB |
| --- | --- | --- | --- |
| Counterparty | Pool | Book then pool | Other traders / makers |
| Price source for fill | Oracle + skew | Book + oracle band | Book |
| Liquidity day one | Protocol / LP | Mix | Maker network |
| Onchain depth | Low (state: pool params) | Medium | High (full book) |
| Best for | Bootstrap | Transition | Mature markets |

## Non-goals

- Day-one fully onchain CLOB for every TradFi market
- Letting last-trade print become the liquidation mark
- Separate vaults per matching mode

See [11 — Migration](./11-migration-path.md) for the rewiring sequence.
