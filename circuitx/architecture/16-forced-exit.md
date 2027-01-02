# 16 — Forced exit

## Role

[10](./10-settlement-pq.md) says a fill is not settled equity until its batch is accepted. [15](./15-batch-proof.md) says what that proof must show. This note is the exit path when batches stop.

The operator may delay settlement. The operator may not trap settled funds. If no new root is accepted for `escape_delay`, a user leaves from the last accepted root, under funds-account authorization, without the operator signing a new batch.

Forced exit is not a liquidation, not a matcher close, and not a payment of live overlay PnL. It pays the settled state the last proof already bound.

---

## When the path opens

The escape clock reads the time of the last accepted root.

```text
last_accepted_at     // timestamp of the last accepted root
escape_delay         // published parameter
escape_open          // now - last_accepted_at >= escape_delay
```

| Event | Clock |
| --- | --- |
| Valid batch accepted, including a heartbeat empty batch | Reset. `last_accepted_at` becomes that acceptance time |
| Proof fails | Unchanged. A bad proof is not a new root |
| Matcher still matching, but no root accepted | Clock keeps running |
| Prover down | Clock keeps running |
| Operator omits one user’s ordinary withdrawal while other batches still land | Ordinary censorship path below. The global clock may still be closed |

Escape mode is global: it opens for every account when the venue has posted no accepted root for `escape_delay`. A single omitted withdrawal, while batches still land, uses the same valuation and authorization rules after that account’s own wait, without waiting for the whole venue to stall.

`escape_delay` is published with the market set. It gives a late honest batch time to land. It is not an operator veto. Exact durations stay open decision #6 in [`../ARCHITECTURE.md`](../ARCHITECTURE.md). This note fixes the rules those durations serve.

---

## Claim

```text
ForcedExit {
  claim_id
  account_id
  root_id                 // last accepted root named by the claim
  exit_address
  claimed_at
}
```

Rules:

- The funds account authorizes the claim. A session signature is not enough ([02](./02-accounts-auth.md)).
- `root_id` is the accepted root at claim time. A claim against a live matcher snapshot is invalid.
- The destination is the recorded exit address, or a one-time destination the funds account authorized. A session cannot redirect it.
- `claim_id` is unique. A replay returns the original claim and writes nothing a second time.
- One live custody exit per account. A pending ordinary withdrawal and a forced-exit claim cannot both pay.
- On the native path, L1’s one-live-custody-action rule still holds. Forced exit does not open a second free balance beside an in-flight L1 delay ([02](./02-accounts-auth.md)).

The claim freezes that account’s settled free equity. It cannot open new risk. Trading sessions on that account stop placing increasing risk while the claim is live.

---

## Valuation

Valuation reads only the named accepted root.

```text
1. Open settled_cash, settled_positions, settled rests, and pending withdrawals
   already debited under that root.
2. Cancel settled resting orders. Unused locks return. Cancel realizes no PnL.
3. Value each settled position at that market’s last committed valid mark
   under the named root.
4. Realize PnL with the published integer rules ([08](./08-orders-positions.md)).
5. Apply collateral price and haircut from the committed collateral marks
   ([05](./05-risk-margin.md)).
6. exit_equity = max(0, settled equity after those closes, minus amounts
   already pending withdrawal under that root).
```

| Included | Why |
| --- | --- |
| Settled cash | Already bound by the accepted root |
| Settled positions | Closed or valued at the last committed valid mark |
| Settled resting locks | Cancelled and returned before payment |
| Final deposits already in that root | Already settled cash |
| Haircut and depeg rules | Collateral is not counted above the published valuation |

| Excluded | Why |
| --- | --- |
| Unsettled fills | Never entered an accepted batch ([08](./08-orders-positions.md), [10](./10-settlement-pq.md)) |
| Live matcher profit | Overlay state. A crash can discard it |
| Pending deposits not in the root | Not credited yet |
| Operator quote or last trade | Not a mark |
| A later oracle reread | Valuation uses the marks committed with the named root |

`exit_equity` cannot be negative. If the closes leave bad debt, the account is paid zero and the shortfall posts to insurance, the same conservation rule as a settled liquidation ([03](./03-collateral-vault.md), [09](./09-funding-liquidations.md)). Forced exit does not socialize that debt onto other users’ claims.

### Marks used

Each market names one valuation mark from the accepted root:

- Crypto: the last committed valid mark under that root.
- Session market, after a clean close: the last committed valid close mark. That held mark may value existing positions for exit. It is still not a liquidation mark ([14](./14-stocks-tradfi-sessions.md)).
- Invalid mark at the last root: the previous committed valid mark, not the invalid print. An invalid mark cannot invent a new valuation.

If a market has no committed valid mark under the named root, that market’s positions cannot be valued. The claim waits, or the published halt rule pays only settled cash that does not depend on that mark. It does not guess a price.

Ordinary withdrawals stay frozen while a mark is invalid. Forced exit is the separate path that still uses the last committed valid mark ([03](./03-collateral-vault.md), [04](./04-oracle-marks.md)).

---

## Delay and supersession

A claim does not pay at submission.

```text
claim accepted
  → claim_delay starts
  → if a valid newer root is accepted before payment, that root governs
  → if no newer root supersedes the claim, pay exit_equity
```

`claim_delay` is published. On the native path it is at least the L1 account’s applicable delay, and a watcher alert may extend it, matching L1 deliberation. CircuitX does not invent a second guardian clock ([02](./02-accounts-auth.md)).

| During `claim_delay` | Result |
| --- | --- |
| No new accepted root | Claim stands against the named root |
| Valid newer root accepted | Newer root governs. The claim is void or recomputed against that root. It does not pay the old valuation |
| Operator posts nothing | Delay expires. Payment proceeds |
| Operator asks the user to wait longer | Ignored. The published delay is the wait |

A late honest batch can still land. If it lands, settled state moves, and ordinary withdrawal is available again from the new root. Forced exit does not freeze the venue. It stops the operator from using silence as a lock.

If a newer root is accepted after `claim_delay` but before payment confirms, payment still follows the published race rule: the last accepted root at payment time governs, and a claim that no longer matches that root is recomputed or refused. It is never paid twice.

---

## Payment

```text
1. Recheck claim authorization, named root, and exit_equity
2. Debit the account’s settled equity by the amount paid
3. Pay the recorded exit address
4. Mark claim_id paid
5. On the native path, the L1 account authorizes the release
```

- Session keys cannot finish the payment.
- A pending ordinary withdrawal already debited under the named root is paid or cancelled under its own id. Forced exit does not pay that amount again.
- Payment is idempotent. Seeing `claim_id` twice does not debit twice.
- L1 unavailability does not invent a confirmed release. Custody stays until the authorized movement confirms ([10](./10-settlement-pq.md)).

Forced exit is a vault posting. Conservation still holds: the debit equals the amount paid, plus any insurance cover of bad debt. Nothing is created.

---

## Ordinary withdrawal while batches still land

If the operator keeps accepting batches but omits one user’s withdrawal:

1. The user may resubmit the ordinary withdrawal. Inclusion in a later batch is the normal path.
2. If that account’s authorized withdrawal is still unpaid after `escape_delay`, the account may file forced exit against the current accepted root.
3. Valuation still ignores unsettled fills. The live root may already include later settled batches. The claim names that current accepted root, not an older one the user prefers.

This path does not let a user pick a stale root after newer settled losses. The accepted root at claim time is the state.

---

## What forced exit does not do

| Action | Why it is outside this path |
| --- | --- |
| Pay unmatched fills | Those fills are not settled |
| Liquidate other accounts | Liquidation needs a live confirmed mark and a batch ([09](./09-funding-liquidations.md)) |
| Let a session key withdraw | Custody stays with the funds account |
| Let the operator refuse payment after the delay | Delay is the wait, not a veto |
| Rewrite the last accepted root | Only a valid batch moves the root ([15](./15-batch-proof.md)) |
| Prove the operator was online | Liveness failure opens this path. It does not rewrite history |

A valid forced exit can still leave unmatched profit unpaid. That is the cost of refusing to treat the live book as custody.

---

## Two tracks

| Concern | Current rails | Native PQ path |
| --- | --- | --- |
| Who authorizes the claim | Funds wallet | Starknet L1 hash-based authorization |
| Which root is named | Last accepted CircuitX root | Same root |
| Valuation | Last committed valid mark | Same marks |
| Payment | Current vault | L1 release after account authorization |
| Delay | Published `claim_delay` | At least the L1 account delay, plus watcher alerts where the account uses them |

Migration changes who signs the claim. It does not change the root, the marks, or the rule that unsettled fills are not paid ([11](./11-migration-path.md)).

---

## Failure modes

| Failure | Forced-exit behavior |
| --- | --- |
| Matcher down | Clock runs. Claims open after `escape_delay` |
| Prover down | Same. Last accepted root remains the state |
| Invalid proof | Root unchanged. Clock unchanged |
| Mark invalid | Ordinary withdrawal frozen. Forced exit uses last committed valid mark |
| Session tries to claim | Reject |
| Claim names a live overlay | Reject |
| Newer root lands in the delay | Newer root governs |
| Account underwater after valuation | Pay zero. Insurance covers the shortfall |
| L1 unavailable | Do not treat an unconfirmed release as paid |
| Replay of `claim_id` | Return the original claim |

---

## Invariants

1. Forced exit pays from an accepted root, never from the live matcher.
2. Unsettled fills that never entered an accepted batch are not paid.
3. Open settled positions value at the last committed valid mark under the named root.
4. Resting orders under that root cancel and unlock before payment. Cancel realizes no PnL.
5. Session keys cannot file or finish a forced exit.
6. `escape_delay` and `claim_delay` are published waits. They are not operator vetoes.
7. A valid newer accepted root supersedes a claim that has not paid.
8. `claim_id` pays once.
9. Underwater exit pays zero. Bad debt posts to insurance.
10. Conservation holds across the debit, the payment, and insurance.
11. The operator can delay settlement. The operator cannot make silence the custody rule.

---

## Related

- Settlement flow and the short forced-exit sketch this chapter expands: [10](./10-settlement-pq.md)
- Vault buckets and the short valuation sketch: [03](./03-collateral-vault.md)
- Settled vs live positions: [08](./08-orders-positions.md)
- Who may authorize custody: [02](./02-accounts-auth.md)
- Marks and invalid-mark freeze: [04](./04-oracle-marks.md)
- Session close marks: [14](./14-stocks-tradfi-sessions.md)
- Batch proof and heartbeat roots: [15](./15-batch-proof.md)
- Insurance and bad debt: [09](./09-funding-liquidations.md)
- Migration of custody signatures: [11](./11-migration-path.md)
- Opening a private settled position on forced exit: [17](./17-position-privacy.md)
