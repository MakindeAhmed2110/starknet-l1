![CircuitX Post-Quantum Codebase](./circuitx-banner.jpg)

# CircuitX

The first native **post-quantum perpetual DEX** on Starknet — crypto, stocks, and TradFi, built for rails that can still matter in a post-quantum world.

| | |
| --- | --- |
| Live app | [circuitx.trade](https://www.circuitx.trade/) |
| Docs | [docs.circuitx.trade](https://docs.circuitx.trade/) |
| Product / PQ codebase | [github.com/MakindeAhmed2110/circuitx-pq](https://github.com/MakindeAhmed2110/circuitx-pq) |
| Base layer we track | this repo — [Starknet L1](https://github.com/starkware-libs/starknet-l1) |
| Architecture summary | [ARCHITECTURE.md](./ARCHITECTURE.md) |
| Component plans | [architecture/](./architecture/) (CLOB matching, oracles, STARK settlement, batch proof, forced exit) |

## Why we build here

Most perp venues chase liquidity on cryptography that assumes elliptic curves stay hard forever. Starknet’s bet is different: STARK proofs and hash-based signatures are the foundation of a base layer meant to survive quantum and AI-accelerated attack surfaces.

**CircuitX’s thesis is simple:** put leverage where the cryptography has a future.

- STARKs already give Starknet a post-quantum proof stack.
- Starknet L1 brings that same hash-based branch to authorization (who signed) and settlement (what is final).
- A perpetual DEX that settles natively on that stack is not a narrative pivot — it is the market primitive that belongs on a hundred-year base layer.

We are not waiting for PQ to become a conference slide. We are building the exchange **alongside** the L1 that makes native post-quantum settlement real.

## How we build alongside Starknet L1

This folder sits next to Starknet L1’s post-quantum node, ledger, and prover work so CircuitX can stay in lockstep with the protocol as it lands — accounts, signatures, settlement, and proof formats — instead of bolting a DEX onto a finished chain after the fact.

```text
┌─────────────────────────────────────────────────────────┐
│  CircuitX (perp DEX)                                    │
│  orders · margin · markets · wallets · settlement UX    │
└───────────────────────────┬─────────────────────────────┘
                            │ native accounts + settlement
                            ▼
┌─────────────────────────────────────────────────────────┐
│  Starknet L1 (this repository)                          │
│  PQ signatures · ledger · P2P · proofs · testnet path   │
└─────────────────────────────────────────────────────────┘
```

### Two tracks, one destination

| Track | What ships | Status |
| --- | --- | --- |
| **Live product** | Trade crypto, stocks, and TradFi perps from a Starknet-facing wallet on current rails | Live on [circuitx.trade](https://www.circuitx.trade/) |
| **Native PQ path** | Native accounts, native settlement, and post-quantum foundations on Starknet L1 | Tracks L1’s public testnet horizon (~45 days from open-sourcing) |

Until the post-quantum testnet is public, CircuitX stays available on current rails. When L1 testnet opens, CircuitX deploys natively on it — same product thesis, settlement that matches the cryptography.

### What “native” means for us

1. **Accounts** — trading identity and funds wallets that speak Starknet L1’s authorization model (hash-based signatures, not a temporary ECDSA bridge forever).
2. **Settlement** — deposits, withdrawals, and position settlement that land on the PQ base layer once it is live.
3. **Proofs** — stay aligned with Starknet’s STARK / authorization-proof stack so the DEX does not invent a parallel trust story.
4. **Agility** — follow L1’s multi-scheme design so CircuitX can move with the network if signature schemes change.

Product code lives in [circuitx-pq](https://github.com/MakindeAhmed2110/circuitx-pq). This `circuitx/` tree is the bridge document and working space inside the Starknet L1 checkout: how the DEX rides the L1 timeline, and where L1-facing integration notes land as the testnet path firms up.

## What traders get

- Perpetual markets across **crypto, stocks, and TradFi**
- Deposit / withdraw against a Starknet wallet flow (see [docs](https://docs.circuitx.trade/))
- Mainnet trading **now**, with a clear path to **native post-quantum** deployment when Starknet L1 testnet ships

## Links

- App: https://www.circuitx.trade/
- Docs: https://docs.circuitx.trade/
- Post-quantum thesis (product): https://docs.circuitx.trade/ (start with the post-quantum overview)
- CircuitX PQ repo: https://github.com/MakindeAhmed2110/circuitx-pq
- Starknet L1: this repository (see root `AGENTS.md` and `docs/agents/WORKING_DESIGN.md` for the protocol as implemented)
- Starknet L1 product page: https://www.starknet.io/L1/

---

*Liquidity without longevity is borrowed attention. CircuitX is the perp DEX built for the chain that is building for what comes next.*
