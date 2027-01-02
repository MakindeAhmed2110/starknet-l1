# 15 — Batch proof statement

## Role

[10](./10-settlement-pq.md) says a batch becomes settled only after its STARK is accepted. This note is the statement that proof must establish.

The proof shows that `new_root` is the legal successor of `prev_root` under the published exchange rules, using only the events and marks committed in that batch. It does not show that the operator was fast, that the UI drew the right book, or that an L1 withdrawal has already been paid.

L1 authorization proofs, in this repository, prove which keys signed L1 transactions. A CircuitX batch proof is a separate statement: this interval of exchange events is valid. One does not stand in for the other.

The exact hash `H` and field encoding remain open decision #3 in [`../ARCHITECTURE.md`](../ARCHITECTURE.md). This note fixes *what* is proven. The hash choice does not change the rules below.

---

## Public statement

The verifier sees a public output and accepts the batch only if the proof verifies for that output.

```text
PublicOutput {
  batch_id
  prev_root
  new_root
  first_seq, last_seq          // per market, contiguous with the previous accepted batch
  batch_commitment             // commitment to the ordered batch body
  mark_commitments[]           // market_id, mark_id, price, timestamp, source_count, validity
  session_commitments[]        // session markets only: state, calendar version, gap result
  deposit_total
  withdrawal_total
  fee_pool_delta
  insurance_delta
  backstop_delta
}
```

`batch_commitment` binds the ordered body: deposits, orders, fills, funding, withdrawals, fees, corporate actions, and insurance movements. A body that does not open to that commitment is a different batch.

Acceptance is ordered. Batch `n+1` names `prev_root` equal to the accepted `new_root` of batch `n`. A failed proof leaves the accepted root unchanged.

---

## Witness

The witness is the data the prover opens. The first settlement circuit may keep position fields in the witness while the accepted root still binds the resulting balances ([08](./08-orders-positions.md), [10](./10-settlement-pq.md)).

```text
Witness {
  previous state opening          // accounts, positions, rests, locks, sessions, vault buckets
  deposits[]
  session grants and revocations[]
  orders[]                        // accepts, cancels, amends, expiries, halt cancels
  book queues at each match
  fills[]
  trigger activations[]
  funding[]
  liquidations[]
  withdrawals[]
  corporate_actions[]
  marks and session clocks used
  per-event margin snapshots
  signatures
}
```

The proof recomputes the transition. It does not trust a matcher log, a UI snapshot, or a later oracle reread.

---

## State the roots bind

`prev_root` and `new_root` bind the settled exchange state, including:

| Bound state | Why the proof needs it |
| --- | --- |
| Account settled cash, positions, locks | Equity, free equity, withdrawable balance |
| Resting orders and their `seq` | Price-time priority and remaining size |
| Session grants | Who was allowed to sign at accept time |
| Fee pool, insurance, backstop | Conservation across protocol buckets |
| Last applied sequence per market and position | Idempotent, ordered application |
| Committed marks and session state | Margin, funding, bands, liquidations |
| Deposit and withdrawal ids already seen | No double credit or double debit |
| Exit address | Withdrawal destination, changed only by the funds account |

Live matcher overlay — pending deposits, unmatched profit, unproven fills — is outside both roots ([03](./03-collateral-vault.md)).

---

## Application order

Inside one batch, events apply in a fixed order. The proof follows that order. A later event may not rewrite an earlier posting.

```text
1. Open prev_root
2. Apply finalized deposits
3. Apply session grants, revocations, and expiries that fall in the interval
4. Apply corporate actions committed for session markets
5. For each market, in seq order:
     accepts, amends, cancels, expiries, halt cancels
     trigger activations
     fills, including liquidation fills
6. Apply funding for each interval boundary covered by the batch
7. Apply authorized withdrawal debits
8. Recompute equity, locks, and liquidatable checks on the committed marks
9. Close new_root and the public deltas
```

Per-market `seq` is contiguous. A gap, a duplicate `seq`, or a fill applied twice is invalid ([07](./07-clob-matching.md), [08](./08-orders-positions.md)).

Cross-market events in the same batch still see the account state after earlier postings in this order. Funding that lands before a liquidation check can make the account liquidatable. Funding that lands after the check cannot be used to justify a liquidation that already ran.

---

## What the proof checks

### 1. Roots and sequence

- `prev_root` is the last accepted root.
- Every market’s `first_seq` continues the previous accepted `last_seq`.
- `new_root` is the root of the state after the ordered application.
- `batch_id`, `deposit_id`, `fill_id`, `withdrawal_id`, and `client_order_id` are unique in the ways [08](./08-orders-positions.md) and [10](./10-settlement-pq.md) require. A replay returns the original result and writes nothing a second time.

### 2. Marks and session clocks

Each mark used for margin, bands, funding, or liquidation is the mark committed in this batch ([04](./04-oracle-marks.md)).

The proof checks the committed fields, not a fresh read:

- price, decimals, timestamp, source count, validity
- confirmation state: held mark, unconfirmed jump, or confirmed mark
- for a session market: calendar version, session state, close mark or live mark, gap confirmation ([14](./14-stocks-tradfi-sessions.md))

A mark committed as invalid cannot open risk, cannot fund, and cannot liquidate. A held close mark on a stock or TradFi market is not a liquidation mark. An opening-window liquidation is valid only if the proof shows gap confirmation completed on the committed marks.

### 3. Trading authorization

For every order, cancel, amend, and cancel-all ([02](./02-accounts-auth.md)):

- the signer is the funds account, or a session of that account
- a session grant was authorized by the funds account
- the grant was unexpired and unrevoked at accept time
- the action, market, notional, and leverage sit inside the grant
- expiry is checked again at match time, under the published rest-survival rule. Default: expiry cancels that session’s rests

A session signature cannot authorize a deposit, withdrawal, forced exit, exit-address change, or a new grant.

### 4. Order validity

At accept time the order obeyed market state and order rules ([07](./07-clob-matching.md), [08](./08-orders-positions.md)):

- market open for new risk, or the action is a cancel
- tick, lot, size bounds
- reduce-only, post-only, and time-in-force
- FOK either fills in full or writes no fill
- post-only does not take
- trigger orders stay inactive until the committed mark crosses the trigger, and do not fire on an invalid mark

A rejected order writes no lock, no fill, and no position change.

### 5. Risk at accept and at match

Increasing risk requires a valid committed mark ([05](./05-risk-margin.md)).

The proof recomputes:

- collateral value after price and haircut
- initial margin, leverage cap, OI cap, notional cap
- resting lock for the size that may rest or fill
- reduce-only exception: a close may lock only what the close needs

A maker whose free equity no longer backs a rest is cancelled at match time. That cancel is not a liquidation. A withdrawal cannot take equity that backs positions or rests.

Stock and TradFi accounts that cannot support overnight margin are reduce-only. The proof does not liquidate them on the held close mark.

### 6. Matching

Each book fill obeyed [07](./07-clob-matching.md):

- fill price equals the resting order’s price
- better price fills before worse price
- at one price, earlier `seq` fills before later `seq`
- filled size never exceeds accepted remaining size
- self-trade prevention followed the market’s published STP policy
- bands: while bands were enforced, no fill printed outside the mark band
- liquidation fills stayed inside `mark ± liq_band`

Already-applied fills stay applied if a later level fails. The proof checks the ordered walk, including maker risk cancels and STP skips.

### 7. Positions and realized PnL

Each fill updates both sides through the netting rules in [08](./08-orders-positions.md):

- one net position per `(account_id, market_id)`
- open, increase, decrease, close, flip
- partial close leaves entry unchanged
- `cost_basis` uses the published integer floor rule
- a full close zeroes `cost_basis`
- reduce-only and liquidation fills never increase or flip the reduced account
- fees and funding do not change size, entry, or `cost_basis`

A flip writes both postings: close of the old side, then open of the residual. The residual passed risk at accept time.

### 8. Vault postings

Every money movement is a vault posting ([03](./03-collateral-vault.md)):

- rest, fill, cancel, and amend move locks and free equity
- fill fees post between the account and the fee pool
- maker rebates come from the fee pool
- realized PnL posts to realized cash in the same batch as the fill
- liquidation fee and penalty post to insurance, capped at remaining positive equity
- bad debt credits the account back to zero and debits insurance

No posting mints unbacked equity.

### 9. Funding

For each funding event ([09](./09-funding-liquidations.md)):

- the committed mark and index were valid
- the rate matches the published sample, clamp, and cap rules
- session markets post no funding for a closed, pre-open, or halted interval
- longs and shorts transfer the same total: `sum(debits) == sum(credits)`
- funding changes cash only

If the mark was invalid for the interval, the batch posts no funding for that interval.

### 10. Liquidations

A liquidation is valid only if the proof shows the account met the liquidation test on the committed mark ([05](./05-risk-margin.md), [09](./09-funding-liquidations.md)):

1. mark valid
2. mark confirmed
3. equity below maintenance
4. confirmation window complete, or hard breach on two consecutive confirmed marks
5. liquidations not paused

Then:

- that account’s rests on the affected markets were cancelled first
- equity was rechecked after the unlock
- size was partial or full under the published rule
- book fills inside the band ran before any backstop remainder
- remainder went to backstop, not to a print outside the band
- if insurance is below its floor, new risk is halted
- ADL, if the published last-resort rule fires, follows the deterministic ranking and is proven like any other close

A breach that recovered inside the window is not a liquidation and charges no penalty.

### 11. Deposits and withdrawals

- A deposit credits only after the inbound transfer is final, and only once.
- A withdrawal debits only settled free equity, after position margin and resting locks.
- The withdrawal carries funds-account authorization. A session signature is not enough.
- The destination is the recorded exit address, or a one-time destination the funds account authorized.
- While the mark is invalid, ordinary withdrawals follow the freeze rule in [03](./03-collateral-vault.md). Forced exit is a separate path against the last accepted root, after `escape_delay` ([16](./16-forced-exit.md)).

The batch proof shows the debit was legal. The L1 release still needs L1 authorization. Settlement of the debit and payment of the asset stay distinct steps ([10](./10-settlement-pq.md)).

### 12. Corporate actions

A split, dividend, merger, or delist on a session market is valid only if the official action is committed in the batch ([14](./14-stocks-tradfi-sessions.md)).

- a split preserves notional and is not a PnL event
- a cash dividend posts zero-sum between longs and shorts
- a missing official amount keeps the market halted
- delist cash settlement uses the committed official price, or the last committed valid mark only under the published delist rule

### 13. Conservation

After the batch:

```text
sum(user equity deltas)
  + fee_pool_delta
  + insurance_delta
  + backstop_delta
  == deposit_total - withdrawal_total
```

Funding nets to zero across accounts. Dividends net to zero across accounts. Realized PnL is a transfer between the two sides of a close, after the published rounding. Fees move value into the fee pool. Nothing is created.

The public `deposit_total`, `withdrawal_total`, `fee_pool_delta`, `insurance_delta`, and `backstop_delta` equal the sums the witness opens.

### 14. Empty batches

An empty batch may advance a heartbeat root only if the escape-hatch clock requires a posted root. It cannot change balances, positions, locks, or protocol buckets.

---

## Invalid-mark batches

When a market’s committed mark is invalid, the batch may still include:

- cancels and expiries
- reduce-only actions the halt rules allow
- deposits that are already final
- withdrawals the freeze rule still permits

It may not include new risk, funding on that mark, or liquidations on that mark ([04](./04-oracle-marks.md), [10](./10-settlement-pq.md)).

---

## What the proof does not claim

| Claim | Why it is outside the statement |
| --- | --- |
| The matcher included every live order immediately | Liveness. Unproven matches are not settled |
| The UI book matched the matcher | Display is a projection of events |
| An L1 transfer has confirmed | Custody payment is a later authorized movement |
| The operator chose a fair mark | The proof uses the committed mark and its validity flags. Feed construction stays in [04](./04-oracle-marks.md) and [13](./13-pragma-feeds.md) |
| Position size and side are hidden | Privacy is a later circuit ([17](./17-position-privacy.md)). The first statement may keep those fields in the witness |

A valid proof can still describe a slow operator. It cannot describe an illegal successor state.

---

## Replay

A disputed fill, funding payment, or liquidation is replayed from:

1. `prev_root`
2. the batch body that opens `batch_commitment`
3. the committed marks and session state

The replay applies the same order and the same integer rules. A private matcher log is not the settlement record ([09](./09-funding-liquidations.md), [10](./10-settlement-pq.md)).

---

## Verifier result

| Result | Effect |
| --- | --- |
| Proof verifies for the public output, and `prev_root` is the accepted root | `new_root` becomes accepted. Settled balances are the balances under `new_root` |
| Proof fails | Root unchanged. The builder may rebuild the batch. It may not skip ahead |
| `prev_root` is stale or unknown | Reject |
| Sequence gap | Reject |
| Conservation fails | Reject |

---

## Invariants

1. The public output binds `prev_root`, `new_root`, the sequence range, and the batch commitment.
2. The proof uses the marks and session state committed in the batch.
3. Events apply once, in the published order.
4. Session keys can trade inside a live grant. They cannot move custody.
5. Fill price is the resting price. Priority is price, then time.
6. Position updates follow the netting and integer `cost_basis` rules.
7. Liquidation requires the full liquidation test on a confirmed valid mark.
8. Deposits credit once, after finality. Withdrawals debit settled free equity only.
9. Conservation holds across users, fee pool, insurance, and backstop.
10. A failed proof does not move the accepted root.
11. L1 authorization proofs and CircuitX batch proofs stay separate statements.
12. Privacy may later hide witness fields. It may not change this successor relation ([17](./17-position-privacy.md)).

---

## Related

- Settlement flow, deposits, withdrawals, forced exit: [10](./10-settlement-pq.md), [16](./16-forced-exit.md)
- Matching rules the proof recomputes: [07](./07-clob-matching.md)
- Orders, fills, netting, commitments: [08](./08-orders-positions.md)
- Session grants and what each signer may do: [02](./02-accounts-auth.md)
- Vault postings and conservation: [03](./03-collateral-vault.md)
- Marks committed into the batch: [04](./04-oracle-marks.md), [13](./13-pragma-feeds.md)
- Margin and the liquidation test: [05](./05-risk-margin.md)
- Funding, liquidations, insurance, ADL: [09](./09-funding-liquidations.md)
- Session clocks and corporate actions: [14](./14-stocks-tradfi-sessions.md)
- Position privacy: [17](./17-position-privacy.md)
