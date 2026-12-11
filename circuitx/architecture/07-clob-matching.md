# 07 — CLOB matching (Phase C target)

## Role

Fully **onchain central limit order book**: makers rest bids/asks; takers cross; matching enforces **price-time priority** under protocol rules, with settlement on the PQ spine.

## Book shape

```text
Asks (sell)     price ↑
  105.2 | 3.0
  105.0 | 1.2
  ───────────── mid
  104.8 | 2.0
  104.5 | 5.5
Bids (buy)      price ↓

Each level: price → FIFO queue of orders (size, account, order_id, ts)
```

## Components

```text
┌──────────────────────────────────────────────────────────┐
│ Onchain CLOB                                             │
│  ┌────────────┐  ┌────────────┐  ┌────────────────────┐  │
│  │ Order      │  │ Matcher    │  │ Priority /         │  │
│  │ store      │─►│ (cross &   │─►│ price-time rules   │  │
│  │            │  │  fill)     │  │                    │  │
│  └────────────┘  └─────┬──────┘  └────────────────────┘  │
│                        │                                 │
│                        ▼                                 │
│              fill posts → risk → vault → positions       │
└──────────────────────────────────────────────────────────┘
```

| Piece | Job |
| --- | --- |
| **Order store** | Resting orders, status, locks |
| **Matcher** | Match incoming order against opposite side |
| **Priority** | Best price first; same price → earlier time |
| **Cancel / replace** | Free margin locks; maintain priority rules |
| **Self-trade prevention** | Policy: cancel-oldest / reject / decrement |

## Match path (taker)

```text
1. User submits limit or market (onchain tx or L2 intent → settle onchain)
2. Risk locks IM / order margin
3. Matcher walks book:
     while size_left && opposite exists && price crosses
         fill min(size_left, head.size) at head.price
         emit Fill(source=book)
         update maker/taker positions via risk+vault
4. Remainder:
     market → reject leftover or partial per policy
     limit → rest on book at limit price
5. Update best bid/ask events for indexers
```

## Onchain vs assisted

Destination is **fully onchain** matching authority. Interim (Phase B) may:

- keep book offchain for speed
- settle fills onchain in batches
- still emit the same `Fill` schema

Phase C removes “offchain book as source of truth.” The chain’s order store is authoritative.

## Oracle still present

```text
Book mid / last ──► display, discovery
Mark (oracle)   ──► PnL, funding, liquidation, circuit breaker

If best bid/ask outside mark ± band:
  - pause crossing
  - or cancel breached resting orders
  - or require reduce-only
```

## Gas / L1 realism

Starknet L1 is a **lean settlement** layer. Practical deployment:

| Option | Notes |
| --- | --- |
| **CLOB on L2, settle to L1** | Likely path for dense books; L1 gets balances / batches |
| **Sparse onchain book on L1** | Possible for thin markets / checkpoints |
| **STARK batch of matches** | Prove matching correctness; post root to L1 |

“Fully onchain CLOB” means **matching rules and balances are not custodial-operator truth** — not that every price level lives in an L1 storage slot if L2+proof is the scalable design.

Document the chosen deployment in implementation when fixed; keep the **logical** CLOB here.

## Maker UX

- Post limit, cancel, amend (amend may lose time priority — policy choice)
- Margin locked while resting
- Rebates / fee tier optional later

## Export for the rest of the system

```text
Fill { account, market, side, size, price, source: book, maker_order, taker_order, ts }
BookDelta { market, bids[], asks[], ts }
```

Same vault/risk consumers as AMM fills.
