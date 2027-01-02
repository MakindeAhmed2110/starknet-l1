# CircuitX — Post-Quantum Perp DEX Architecture

**Working design for CircuitX**, not a frozen specification. It describes how we build the first native post-quantum perpetual DEX alongside Starknet L1: what is live today, what lands on the PQ base layer, and how the pieces connect.

| | |
| --- | --- |
| Product | [circuitx.trade](https://www.circuitx.trade/) |
| Docs | [docs.circuitx.trade](https://docs.circuitx.trade/) |
| Product / PQ codebase | [circuitx-pq](https://github.com/MakindeAhmed2110/circuitx-pq) |
| Base layer | Starknet L1 (this repository) |
| Thesis | [README.md](./README.md) |
| Component plans | [architecture/](./architecture/) — off-chain CLOB matching, STARK settlement, PQ exits |

The folder [`architecture/`](./architecture/) is the detailed component plan (accounts, vault, oracle, risk, CLOB matching, market makers, stocks and TradFi sessions, settlement, batch proof, forced exit, migration). This file stays the short system summary.

---

## 1. Goal

CircuitX is a perpetual futures venue for **crypto, stocks, and TradFi**. The architecture has one non-negotiable constraint:

> Settlement, accounts, and authorization must converge on Starknet L1’s post-quantum stack — hash-based signatures and STARK proofs — not remain forever on elliptic-curve bridges.

Privacy (position commitments, ZK) and market UX (orders, leverage, funding) sit **above** that constraint. They do not replace it.

---

## 2. Design principles

1. **Settlement first.** A perp that cannot settle under PQ authorization is a demo, not a permanent market.
2. **Two tracks, one product.** Ship usable markets on current Starknet rails; keep the native PQ path as the destination architecture, not a rewrite.
3. **Lean on L1 for crypto.** Do not invent a parallel signature or proof story. Use L1 accounts, authorization proofs, and STARK verification as they land.
4. **Modular trading core.** Router → handlers → datastore / vault / risk — one job per component (carried from CircuitX’s prior Starknet design).
5. **Commitments over broadcast books.** Prefer position commitments and proofs over dumping full margin state into a public mempool theater.
6. **Operator for speed, proof for truth.** The matcher may run off-chain. A batch is final only after its STARK proof is accepted. Deposits, withdrawals, and forced exits use account authorization.
7. **Agility.** Follow L1’s multi-scheme authorization so CircuitX can rotate signature schemes when the base layer does.

---

## 3. System overview

```text
┌──────────────────────────────────────────────────────────────────────────┐
│  Client layer                                                            │
│  circuitx.trade · wallet connect · order ticket · portfolio · markets    │
└───────────────────────────────┬──────────────────────────────────────────┘
                                │ HTTPS / WS intents
                                ▼
┌──────────────────────────────────────────────────────────────────────────┐
│  Exchange layer (CircuitX)                                               │
│  ┌─────────────┐  ┌──────────────┐  ┌─────────────┐  ┌────────────────┐ │
│  │ API / WS    │  │ Matching &   │  │ Risk engine │  │ Indexer /      │ │
│  │ gateway     │──│ order book   │──│ (margin,    │──│ market data    │ │
│  │             │  │              │  │ liq, OI)    │  │                │ │
│  └─────────────┘  └──────────────┘  └─────────────┘  └────────────────┘ │
│           │                  │                │                          │
│           └──────────────────┼────────────────┘                          │
│                              ▼                                           │
│                   Settlement coordinator                                 │
│                   deposits · withdrawals · position commits · batches    │
└───────────────────────────────┬──────────────────────────────────────────┘
                                │
          ┌─────────────────────┼─────────────────────┐
          ▼                     ▼                     ▼
┌──────────────────┐  ┌──────────────────┐  ┌──────────────────────────────┐
│ Track A (live)   │  │ Oracles / marks  │  │ Track B (native PQ)          │
│ Starknet L2 +    │  │ price feeds      │  │ Starknet L1                  │
│ current rails    │  │ (Pragma / HL /   │  │ PQ accounts · ledger ·       │
│ bridge · vault   │  │  venue mids)     │  │ auth proofs · settlement txs │
└──────────────────┘  └──────────────────┘  └──────────────────────────────┘
```

**Rule:** Track A may power UX and liquidity today. Track B is the canonical architecture for “native post-quantum CircuitX.” Features that cannot migrate to Track B without a rewrite are treated as temporary.

---

## 4. Layered architecture (native PQ target)

The on-settlement design reuses CircuitX’s modular handler model, retargeted at Starknet L1 authorization and settlement.

```text
┌─────────────────────────────────────────────────────────────┐
│ L5  Entry                                                    │
│     PerpRouter — single user/keeper entry for trade ops      │
└───────────────────────────┬─────────────────────────────────┘
                            │
┌───────────────────────────▼─────────────────────────────────┐
│ L4  Handlers                                                 │
│     PositionHandler · OrderHandler · LiquidationHandler      │
│     FeeHandler · FundingKeeper                               │
└───────────────────────────┬─────────────────────────────────┘
                            │
┌───────────────────────────▼─────────────────────────────────┐
│ L3  Market & risk                                            │
│     RiskManager · Funding · OpenInterest · MarketConfig      │
└───────────────────────────┬─────────────────────────────────┘
                            │
┌───────────────────────────▼─────────────────────────────────┐
│ L2  State & assets                                           │
│     DataStore (commitments, OI, configs)                     │
│     CollateralVault (margin, PnL, fees)                      │
│     Collateral asset (USDC / PQ-native stable when available) │
└───────────────────────────┬─────────────────────────────────┘
                            │
┌───────────────────────────▼─────────────────────────────────┐
│ L1  Trust & crypto (Starknet L1 + CircuitX adapters)         │
│     PQ account authorization (hash-based sigs)               │
│     Authorization / STARK proof verification                 │
│     EventEmitter · RoleStore · Oracle adapter                │
│     Optional: position privacy circuit + verifier            │
└─────────────────────────────────────────────────────────────┘
```

### Component responsibilities

| Component | Responsibility |
| --- | --- |
| **PerpRouter** | Single entry; routes open/close/order/liq/fee calls; enforces caller policy |
| **PositionHandler** | Open/close/adjust; margin moves; stores position commitments |
| **OrderHandler** | Market / limit / trigger intents; keeper execution path |
| **LiquidationHandler** | Under-margin detection path; close + reward + vault absorption |
| **FeeHandler** | Trading / funding fee claims into vault accounting |
| **RiskManager** | Initial/maintenance margin, max leverage, OI caps |
| **Funding** | Periodic funding rate from mark vs index, long/short OI |
| **DataStore** | Canonical exchange state: commitments, markets, OI, config |
| **CollateralVault** | Holds collateral; credits/debits realized PnL and fees |
| **Oracle adapter** | Validates Pragma and other feeds; mark moves only after confirmation. See [architecture/04-oracle-marks.md](./architecture/04-oracle-marks.md) and [architecture/13-pragma-feeds.md](./architecture/13-pragma-feeds.md) |
| **Account authorization** | Session grants for orders; funds account for deposit, withdrawal, and forced exit. See [architecture/02-accounts-auth.md](./architecture/02-accounts-auth.md) |
| **Privacy circuit (optional phase)** | Prove valid position transition without revealing size/side/margin |
| **Settlement coordinator** | Off-chain service that batches deposits/withdrawals/settlements onto L1 |

---

## 5. Two-track settlement

### Track A — Live (current rails)

What users touch today on [circuitx.trade](https://www.circuitx.trade/):

```text
Wallet (Privy / Starknet / EVM / Solana)
        │
        ▼
Starknet funds wallet ──deposit USDC──► CircuitX trading balance
        │                                      │
        │                                      ├── perps (crypto / stocks / TradFi)
        │                                      └── spot paths (where enabled)
        │
        ◄──── withdraw / bridge ───────────────┘
```

- Authorization today may still use current Starknet / bridge crypto.
- Trading balance is the exchange ledger the operator and contracts reconcile against.
- STRK (or gas asset) stays for network fees; collateral is separate (USDC-class).

### Track B — Native post-quantum (Starknet L1)

Target once L1 testnet / mainnet path is usable:

```text
PQ account (hash-based auth on Starknet L1)
        │
        ▼
Deposit tx ──► CollateralVault (L1-settled)
        │
        ▼
Trade intents (API) ──► Risk + Matching ──► Position commitment update
        │
        ▼
Settlement batch ──► STARK proof of matching and balances ──► L1 custody under PQ auth
        │
        ▼
Withdraw tx ──► PQ account balance
```

| Concern | Track A | Track B |
| --- | --- | --- |
| Account | Starknet / Privy-linked wallets | Starknet L1 PQ accounts |
| Signature | Current Starknet / bridge schemes | Hash-based (L1 default + agility) |
| Deposit / withdraw | Bridge + trading balance | L1 vault ↔ L1 account |
| Finality story | L2 + bridge trust | L1 settlement under PQ auth |
| Proofs | Optional venue ZK | Align with L1 STARK / auth-proof stack |

Migration rule: **ledger schema and commitment format must be Track-B-compatible from day one**, even while Track A bridges funds.

---

## 6. Critical flows

### 6.1 Deposit

```text
User signs deposit
  → funds locked / bridged into CircuitX custody path (A) or L1 vault (B)
  → Settlement coordinator credits trading equity
  → Indexer emits DepositCredited
  → UI shows withdrawable + used margin
```

Invariants:

- Credit trading equity only after finality rules for that track.
- Never treat pending bridge messages as withdrawable.
- Deposit id is idempotent (replay-safe).

### 6.2 Open / close position

```text
User submits order intent (market / limit / trigger)
  → API authenticates session / account binding
  → RiskManager checks free margin & leverage
  → Matching fills (or rests on book)
  → PositionHandler updates commitment + OI
  → Vault reserves / releases margin
  → Event: PositionOpened | PositionClosed | PositionAdjusted
```

Public vs private:

- **Public minimum:** market id, commitment id, time, fee paid (as required for integrity).
- **Private (phase goal):** size, side, exact margin, entry — behind commitment + proof. See [architecture/17-position-privacy.md](./architecture/17-position-privacy.md).

### 6.3 Liquidation

```text
Oracle mark update
  → Risk engine marks positions
  → Liquidatable set emitted
  → Keeper / LiquidationHandler executes
  → Vault absorbs bad debt per market rules
  → Liquidator reward paid from penalty / insurance params
```

Invariant: liquidations must be **replayable from marks + commitments** so disputes do not depend on a private operator log alone.

### 6.4 Withdraw

```text
User requests withdraw ≤ free collateral
  → RiskManager freezes amount against open risk
  → Settlement coordinator releases on Track A bridge or Track B L1 tx
  → Equity decremented only after chain confirmation
```

---

## 7. Post-quantum crypto surface

What CircuitX consumes from Starknet L1 (and must not reimplement casually):

```text
┌─────────────────────────────────────────────────────────┐
│ Starknet L1                                             │
│  · Hash-based account authorization                     │
│  · Multi-scheme agility                                 │
│  · STARK proofs / authorization proof formats           │
│  · Ledger: balances, nonces, transfers                  │
└───────────────────────────┬─────────────────────────────┘
                            │ CircuitX adapters
                            ▼
┌─────────────────────────────────────────────────────────┐
│ CircuitX                                                │
│  · Account binding (trading key ↔ L1 account)           │
│  · Settlement txs (deposit / withdraw / batch settle)   │
│  · Optional privacy circuits whose verifier is PQ-safe  │
│  · No long-term dependence on ECDSA-only custody        │
└─────────────────────────────────────────────────────────┘
```

### Hard rules

1. **Secret material** (seeds, PQ private keys, session keys) never logged or `Debug`-printed.
2. **Secret-dependent checks** stay constant-time in any CircuitX crypto we own.
3. **Venue ZK** (position privacy) must use hash/STARK-friendly primitives compatible with the L1 story — not a second elliptic-curve island.
4. Known-answer / vector-backed primitives when we implement crypto in-repo; otherwise rely on audited L1 crates.

---

## 8. Data model (canonical)

Minimal objects the PQ path must preserve:

| Object | Key fields | Notes |
| --- | --- | --- |
| **Account** | `account_id`, L1 address / PQ key hash, session bindings | Bound once; rotate via L1 agility |
| **Equity** | `free`, `locked`, `unrealized` (derived) | Derived marks never stored as truth alone |
| **Market** | `market_id`, asset class, tick/lot, max lev, funding params | Crypto / stocks / TradFi |
| **Position** | `commitment`, `market_id`, optional public metadata | Private payload off-chain or in proof witness |
| **Order** | `order_id`, type, side, size, limit/trigger, status | May live operator-side until fill settle |
| **Deposit/Withdraw** | `op_id`, amount, status, tx ref | Idempotent |
| **Batch** | `batch_id`, root / proof ref, included ops | Track B settlement unit |

Commitment sketch (illustrative):

```text
commitment = H(
  account_id,
  market_id,
  side,
  size,
  entry_price,
  margin,
  nonce
)
```

Exact `H` follows the L1 / STARK-friendly hash chosen for CircuitX proofs — fixed in implementation before mainnet PQ settlement.

---

## 9. Trust boundaries

```text
                    ┌──────────────┐
                    │   Trader     │
                    └──────┬───────┘
                           │ intents + signatures
                           ▼
              ┌────────────────────────┐
              │  CircuitX operator     │  ← trusted for liveness & matching
              │  (API, book, risk)     │  ← NOT trusted for silent theft if
              └────────────┬───────────┘     vault + L1 settlement are correct
                           │
                           ▼
              ┌────────────────────────┐
              │  Settlement contracts  │  ← trusted computing base for funds
              │  / L1 vault            │
              └────────────┬───────────┘
                           │
                           ▼
              ┌────────────────────────┐
              │  Starknet L1           │  ← PQ authorization & finality
              └────────────────────────┘
```

| Party | Can | Must not be able to |
| --- | --- | --- |
| Operator | Match, liquidate, halt markets | Withdraw user funds without valid user/L1 auth |
| Keeper | Execute eligible liqs / triggers | Fabricate positions without proofs / auth |
| Oracle / mark source | Move marks | Bypass freshness + deviation guards |
| User | Trade within margin | Steal vault funds or inflate OI |

Phase target: **non-custodial exits** under L1 PQ auth even if the operator is offline (escape hatch / forced withdraw), with documented delay parameters.

---

## 10. Deployment phases

| Phase | What ships | Settlement | Crypto |
| --- | --- | --- | --- |
| **P0 — Live** | App, markets, deposit/trade/withdraw on current rails | Track A | Current Starknet / bridges |
| **P1 — PQ testnet** | Same product surface on Starknet L1 testnet | Track B vault + PQ accounts | Hash-based auth |
| **P2 — Native settlement** | Batched position settlement + forced withdraw | L1 batches | Auth proofs / STARKs as required |
| **P3 — Privacy** | Position commitments + ZK open/close/liq | L1 verifier | STARK-friendly circuits |
| **P4 — Hardening** | Multi-oracle, insurance, escape hatches, scheme agility drills | L1 | Multi-scheme ready |

P0 is production UX. P1+ is the architecture this document optimizes for.

---

## 11. Repository map

| Location | Role |
| --- | --- |
| `circuitx/` (this folder) | Thesis + **architecture** next to Starknet L1 |
| [circuitx-pq](https://github.com/MakindeAhmed2110/circuitx-pq) | Product / PQ implementation workspace |
| Starknet L1 crates (`ledger_core`, `starknet-pq-*`, `prover/`) | Base-layer accounts, net, proofs we settle against |

As implementation lands, keep this file honest: if code diverges, update the diagram and phase table in the same change.

---

## 12. Open decisions

Record resolutions here when made; do not leave silent forks.

1. **Collateral on Track B** — bridged USDC representation vs PQ-native stable.
2. **Matching locus** — off-chain CLOB matching, with on-chain ZK-STARK settlement. See [architecture/07-clob-matching.md](./architecture/07-clob-matching.md), [architecture/10-settlement-pq.md](./architecture/10-settlement-pq.md), and [architecture/15-batch-proof.md](./architecture/15-batch-proof.md).
3. **Commitment hash** — which STARK-friendly hash and encoding endianness.
4. **Privacy timing** — P3 follows native settlement (P2). Public vs hidden fields and private transition proofs are in [architecture/17-position-privacy.md](./architecture/17-position-privacy.md).
5. **Oracle set** — Pragma spot median for listed crypto, with consumer checks, confirmation, and TWAP as a lagging bound. Stocks and TradFi use their own session feeds. See [architecture/13-pragma-feeds.md](./architecture/13-pragma-feeds.md) and [architecture/14-stocks-tradfi-sessions.md](./architecture/14-stocks-tradfi-sessions.md).
6. **Escape hatch delay** — deliberation window aligned with L1 account alert model where applicable. The claim and valuation rules are in [architecture/16-forced-exit.md](./architecture/16-forced-exit.md). Exact durations remain published parameters.

---

## 13. Summary

CircuitX’s architecture is a **perp trading stack** (router, handlers, vault, risk, operator) sitting on a **post-quantum settlement spine** (Starknet L1 accounts, hash-based authorization, STARK-aligned proofs).

- **Today:** ship markets and UX on Track A.
- **Destination:** native Track B settlement so leverage lives on cryptography with a future.
- **Discipline:** every new component must answer — *does this survive the move to Starknet L1 PQ, or is it a temporary bridge?*

That is the architectural thesis. The README is why. This document is how.
