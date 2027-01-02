# 17 — Position privacy

## Role

[08](./08-orders-positions.md) stores a position as a commitment and keeps the fields in the witness. [10](./10-settlement-pq.md) and [15](./15-batch-proof.md) settle that state with a STARK. This note is the privacy phase: what stays public, what the commitment hides, and how an open, close, and liquidation are proved without publishing size, side, entry, or exact margin.

Privacy sits **above** settlement. It does not replace it. A hidden position is still a legal successor of the previous accepted root. A proof that hides a field may not change netting, margin, or conservation.

The exact hash `H` and field encoding remain open decision #3 in [`../ARCHITECTURE.md`](../ARCHITECTURE.md). This note fixes *what* is hidden and *what* is proved. The hash choice does not change those rules.

---

## When it lands

Working resolution of open decision #4: **privacy follows native settlement.**

| Phase | Position fields | Who can read them |
| --- | --- | --- |
| **P0–P1** | Operator ledger | Operator, and the owning account through the app |
| **P2 — Native settlement** | Witness of the batch proof. Root binds balances | Prover and verifier path. Public root does not need to publish every field, but the first circuit may keep them in the witness ([15](./15-batch-proof.md)) |
| **P3 — Privacy** | Commitment on the accepted root. Fields in the owner’s witness | Owner always. Matcher still sees live orders in order to match. Public sees commitments, not size or side |

P3 does not ship before P2. A privacy circuit with no accepted settlement root would hide fields the venue still cannot prove. Live product UX may already avoid broadcasting positions. That is not P3. P3 is a proof that the hidden transition is legal.

Privacy from the **public and from other traders** is the P3 goal. Privacy from the **matcher** is a later problem. The off-chain book must see live orders to apply price-time priority ([07](./07-clob-matching.md)). This chapter does not claim the operator is blind.

---

## What is public and what is hidden

### Public, after P3

| Field | Why it stays public |
| --- | --- |
| `commitment` id, `market_id`, `version` | The accepted root must name the position that changed |
| Update sequence / batch id | Ordering and replay |
| Mark commitments and session state | Margin and liquidation use a committed mark, not a hidden price |
| Deposit and withdrawal totals | Custody movement is a public asset transfer |
| Fee pool, insurance, backstop deltas | Protocol buckets stay auditable |
| Book prices and sizes at each level | A CLOB cannot match a hidden book. Level depth is market data |
| Fill price, fill size, `seq` | The print is the match. Last trade and the tape stay public |
| Liquidation **occurred**, market, band, fill prices | Disputes replay the close. The victim’s remaining size stays hidden |

### Hidden behind the commitment

| Field | Why it is private |
| --- | --- |
| Account’s position `side` and `size` | Other traders should not read inventory |
| `entry_price` / `cost_basis` | PnL reconstruction |
| Exact position `margin` | Shows leverage and remaining room |
| Position nonce | Opening the commitment |
| Per-account funding amount | Publishing it reconstructs size |
| Per-account realized PnL on a partial close | Same leak |
| Link from a public fill to `account_id` | Otherwise the tape rebuilds the position |

### Residual leakage, stated plainly

A public CLOB leaks more than a dark pool.

- Anyone can see that **some** size traded at a price.
- If an account is the only maker at a level, a fill at that level can hint at that maker.
- A public withdrawal amount is visible when assets move.
- Open interest of a whole market may be published as a risk cap. Per-account open interest is not.

P3 hides account-linked position state. It does not hide that the market traded. Do not market it as a fully dark venue.

---

## Commitment

The settled position’s public form is the commitment from [08](./08-orders-positions.md):

```text
commitment = H(
  account_id,
  market_id,
  side,
  size,
  cost_basis,
  margin,
  nonce,
  version
)
```

Rules:

1. Flat is the absence of a live commitment for that `(account_id, market_id)`, or a spent commitment with size zero. Pick one encoding in implementation and keep it. Default: no live record when flat.
2. `version` increments on every position update. An old version cannot be opened as current.
3. `nonce` is fresh on every update. Reusing a nonce across versions is invalid.
4. The old commitment is spent when the new one is accepted. A spent commitment cannot authorize a second transition.
5. Changing any hidden field changes the commitment ([08](./08-orders-positions.md) invariant 12).

The owner stores the opening: fields plus nonce. Loss of the opening does not move settled equity by itself. Recovery is from the account’s own fill history, which the owner (and, today, the operator) can replay. A third party cannot open the commitment from the public root.

---

## Who sees what

| Party | Sees |
| --- | --- |
| **Owning account** | Full position, orders, fills, funding, PnL. Always |
| **Session key** | Same trading view the grant allows. Still cannot withdraw |
| **Matcher / risk operator** | Live orders and positions needed to match and to run the liquidation test. Trusted for liveness, not for custody |
| **Other traders** | Book, tape, public commitments. Not another account’s size or side |
| **Public verifier** | Proof, roots, public totals. Not the witness |
| **Forced-exit path** | The claimant opens **their own** settled position. They do not open anyone else’s |

The user always sees their own position in full ([08](./08-orders-positions.md)). Privacy is not amnesia for the owner.

---

## Live book vs settled privacy

Matching stays off-chain. During the live interval:

- The matcher sees the order, including account, side, size, and price.
- The public book may show aggregated level size. It does not need to show which account owns a rest.
- A fill is live immediately for the two parties. It is settled only after the batch is accepted.

P3 changes the **public settled record**. It does not require the matcher to match blind.

Public market-data `Fill` in the privacy phase drops `maker_account` and `taker_account`. The logical fill still has those fields in the witness so netting and STP can be proved ([07](./07-clob-matching.md), [08](./08-orders-positions.md)).

---

## What each transition proves

Every private update spends one commitment and creates the next. The proof shows the netting rules in [08](./08-orders-positions.md). It does not publish the fields.

### Open or increase

```text
prove:
  old commitment opens (or the account was flat)
  fill is in the accepted batch, signed, margined, and matched
  new size, side, cost_basis follow open/increase netting
  new margin covers IM on the new position
  new commitment opens to those fields
  old commitment is spent
hide:
  size, side, entry, margin, account_id on the public tape
```

### Partial close

```text
prove:
  fill reduces size and does not flip
  entry / surviving cost_basis follow the integer floor rule
  realized PnL posts to the account’s settled cash
  excess margin returns to free equity
  new commitment binds the remainder
hide:
  closed size, remaining size, realized PnL amount
```

The public batch still shows conservation. It does not need to show which account realized how much.

### Full close

The position commitment is spent. Settled cash absorbs realized PnL and released margin. No remainder commitment remains for that market.

### Flip

One fill writes two private postings: close of the old side, then open of the residual ([08](./08-orders-positions.md)). The proof shows both. Publishing only the residual would hide a realized loss.

### Funding

Funding changes cash, not size ([09](./09-funding-liquidations.md)). In P3 the per-account funding delta stays in the witness. The public statement shows `sum(debits) == sum(credits)` for the market. A published per-account funding line would reveal size.

### Corporate actions

A split updates hidden size and entry and preserves `cost_basis` ([14](./14-stocks-tradfi-sessions.md)). A dividend posts hidden cash. The official action itself stays public. The per-account size does not.

---

## Private liquidation

A liquidation is still the test in [05](./05-risk-margin.md) and [09](./09-funding-liquidations.md). P3 changes who can read the victim’s books. It does not change when a close is allowed.

The proof shows, without publishing size or side:

1. The mark is valid and confirmed.
2. The opened position, cash, and locks produce equity below maintenance.
3. The confirmation window completed, or the hard-breach rule fired.
4. That account’s rests were cancelled first.
5. The close size is partial or full under the published rule.
6. Fills stayed inside `mark ± liq_band`.
7. Fee and penalty posted to insurance, capped at remaining positive equity.
8. The new commitment, or a spent close, matches the remaining hidden size.

The public sees that a liquidation filled on that market, at those prices, inside the band. The public does not see the victim’s remaining position.

Keepers do not scan a public list of underwater sizes. The operator, who already sees live risk, emits the liquidation. A later design may let a keeper prove a liquidation from a witness the account or a watchtower holds. Until then, do not pretend keepers are permissionless readers of private positions.

Replay of a disputed liquidation still uses `prev_root`, the batch, and the committed marks ([15](./15-batch-proof.md)). The dispute path opens the witness to the verifier. It does not post that witness to the public tape.

---

## Withdrawals and forced exit

Ordinary withdrawal publishes an amount, because custody movement is public. It still proves the amount came from **settled free equity** after hidden position margin and locks. The proof opens the owner’s commitments in the witness. It does not publish those openings.

Forced exit is the same valuation as [16](./16-forced-exit.md): last accepted root, last committed valid mark, integer close of settled positions. The claimant opens their own commitments to the exit verifier. Other accounts’ commitments stay closed. An operator who withholds openings cannot block a claim the accepted root already bound, once the claimant can open their own witness. If the claimant lost the opening, recovery is replay of that account’s settled fills, not a public dump of the venue.

---

## What the privacy proof must not change

| Rule | Stays |
| --- | --- |
| One net position per `(account, market)` | [08](./08-orders-positions.md) |
| Price-time matching | [07](./07-clob-matching.md) |
| Confirmed mark for PnL and liquidation | [04](./04-oracle-marks.md) |
| Settled vs live buckets | [03](./03-collateral-vault.md) |
| Session keys cannot withdraw | [02](./02-accounts-auth.md) |
| Conservation | [15](./15-batch-proof.md) |
| Forced exit from the last accepted root | [16](./16-forced-exit.md) |

A privacy circuit that uses different netting, a different mark, or a different free-equity check is invalid, even if the fields stay hidden.

---

## Secrets and the witness

- Position openings, nonces, session secrets, and L1 seeds are never logged, printed, or `Debug`-formatted ([02](./02-accounts-auth.md)).
- The gateway may store commitments and public metadata. It does not need to publish openings.
- An indexer that prints account-linked size after P3 is a bug, not a feature.
- Venue ZK uses hash / STARK-friendly primitives compatible with the L1 story. It does not add a second elliptic-curve island ([`../ARCHITECTURE.md`](../ARCHITECTURE.md)).

---

## Failure behavior

| Event | Result |
| --- | --- |
| Proof hides fields but netting does not match the fill | Reject. Root unchanged |
| Public tape still names `account_id` after P3 | Publication bug. Settlement may still be valid. Fix the tape |
| Owner cannot open their commitment | Trading view is broken for that account. Settled equity is unchanged. Recover by replaying that account’s fills |
| Matcher sees positions | Expected. Matcher privacy is not claimed |
| Liquidation without the full test, hidden or not | Invalid |
| Funding published per account after P3 | Leak. Batch public output should show market totals only |

---

## Invariants

1. The owner always sees their own position in full.
2. After P3, public state binds commitments, not size, side, entry, or exact margin.
3. Every private update spends the old commitment and writes a new version with a fresh nonce.
4. Hidden transitions obey the same netting, margin, and conservation rules as the public settlement statement.
5. A fill’s public tape does not name the accounts in P3. The witness still does, so STP and netting can be proved.
6. Per-account funding and realized PnL stay in the witness. Market totals stay public.
7. A liquidation still requires the full liquidation test. Privacy does not pause or invent a close.
8. Withdrawals and forced exits open the claimant’s own commitments. They do not publish other accounts’ positions.
9. Privacy does not change who may withdraw. Session keys still cannot.
10. P3 ships after native settlement. It does not replace the accepted root.
11. Matcher visibility of live orders is not a privacy failure. Publishing that view is.
12. Hash choice does not change these rules. It only changes how the commitment is computed.

---

## Related

- Position fields, netting, commitment sketch: [08](./08-orders-positions.md)
- Settlement interface privacy must preserve: [10](./10-settlement-pq.md)
- Batch proof statement: [15](./15-batch-proof.md)
- Forced exit openings: [16](./16-forced-exit.md)
- Matching and the public tape: [07](./07-clob-matching.md)
- Liquidation test: [05](./05-risk-margin.md), [09](./09-funding-liquidations.md)
- Session authorization and secrets: [02](./02-accounts-auth.md)
- Parent phases and open decisions: [`../ARCHITECTURE.md`](../ARCHITECTURE.md)
