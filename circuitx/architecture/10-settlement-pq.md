# 10 — Settlement, STARK batches, and post-quantum L1

## Role

Matching runs off-chain. Settlement makes the result **chain truth**.

A fill on the matcher is a trading event. It is not final custody. Balances become final only after a batch is proven with a STARK and that proof is accepted. Fund-moving exits then use Starknet L1 hash-based authorization.

The starting design is:

```text
order / cancel
    → off-chain CLOB matcher
    → batch of orders, fills, marks, funding, liquidations
    → STARK proof that the batch obeyed the rules
    → accepted state root and balance updates
    → deposit, withdraw, and forced exit under PQ auth on Starknet L1
```

The book does not live in L1 storage. L1 holds and moves assets. CircuitX proves the exchange transition and settles the resulting balances.

This is the settlement half of [07 — CLOB matching](./07-clob-matching.md). Marks committed here are the ones defined in [04](./04-oracle-marks.md).

## What is pending and what is final

| State | Meaning | Can it be withdrawn? |
| --- | --- | --- |
| **Matched** | Matcher accepted the fill and updated the live book | No |
| **Batched** | Fill is inside a proposed batch, proof not yet accepted | No |
| **Settled** | Proof verified and the new state root accepted | Yes, if free equity covers it |
| **Exited** | Withdrawal authorized and paid from the settled balance | Already left the vault |

The UI may show matched size immediately. Portfolio withdrawable balance uses **settled** equity only.

A matcher crash before a batch is proven can lose unproven matches. It cannot change the last accepted root. Users exit from that root through the forced-withdraw path if the operator does not resume.

## Actors

| Actor | Job | Trust |
| --- | --- | --- |
| **Matcher** | Orders the book and emits fills | Liveness and sequencing. Not balance authority |
| **Batch builder** | Collects a closed interval of events | Must not omit a settled deposit or invent a fill |
| **Prover** | Produces the STARK for that batch | Anyone may prove. A bad proof fails verification |
| **Settlement verifier** | Checks the proof and accepts the new root | On-chain, or the component that posts the accepted root |
| **L1 account** | Authorizes deposit, withdrawal, and forced exit | User’s hash-based key. Session keys cannot do this |
| **User** | Trades in session, exits with account auth | Can leave from the last accepted state |

L1 authorization proofs, in this repository, prove which keys signed L1 transactions. CircuitX matching proofs are a separate statement: this batch of exchange events is valid. Do not treat one as a substitute for the other.

## Batch contents

A batch is a closed, ordered interval.

```text
Batch {
  batch_id
  prev_root              // last accepted state root
  new_root               // state after this batch
  first_seq, last_seq    // matcher sequence covered
  marks[]                // mark id, price, timestamp, source count, validity
  deposits[]             // finalized deposits credited in this batch
  orders[]               // accepts, cancels, amends, expiries
  fills[]                // book fills and liquidation fills
  funding[]              // funding debits and credits
  withdrawals[]          // withdrawal requests included for debit
  fees[]                 // maker, taker, liquidation fees
  insurance_delta
}
```

Rules:

1. `batch_id` and every deposit, fill, and withdrawal id are idempotent. A retry cannot credit twice.
2. Sequence numbers inside the batch are contiguous with the previous accepted batch. A gap is invalid.
3. The batch commits the marks used for margin, funding, and liquidation. The proof uses those marks, not a later reread.
4. A deposit is included only after its inbound transfer is final.
5. A withdrawal is included only if settled free equity covers it after open risk and resting locks.
6. Empty batches are allowed only as heartbeats if the escape-hatch clock requires a posted root. They cannot change balances.

## What the STARK proves

The full statement, application order, public output, and checks are in [15 — Batch proof statement](./15-batch-proof.md). The proof attests that `new_root` follows from `prev_root` and this batch, and that every included event obeyed the published rules.

It must show:

1. **Authorization of trading actions.** Each order, cancel, and amend was signed by the account or by a session key that account granted. The grant itself was authorized by the account, was unexpired, and was not revoked. A session signature cannot authorize a withdrawal. See [02](./02-accounts-auth.md).
2. **Order validity.** Tick, lot, market state, reduce-only, post-only, and time-in-force rules held at accept time.
3. **Risk at accept.** Initial margin, leverage cap, and collateral value after haircut allowed the order. The mark used was the committed mark, and that mark was valid if the order increased risk.
4. **Matching.** Fills followed price-time priority. Fill price equals the resting order’s price. Filled size never exceeds accepted size. Self-trade prevention held.
5. **Bands.** No fill printed outside the mark band while bands were enforced.
6. **Vault postings.** Every fill updates margin, realized PnL, and fees. No fill creates collateral.
7. **Funding and liquidations.** Funding used the committed index and mark. A liquidation happened only if the account was liquidatable under [05](./05-risk-margin.md): valid confirmed mark, equity below maintenance, confirmation rule complete.
8. **Deposits and withdrawals.** Credits match finalized deposits. Debits match authorized withdrawals that passed the free-equity check.
9. **Conservation.** The sum of account equity changes equals deposits, minus withdrawals, plus or minus fees, funding, realized PnL transfers, and insurance movements. Nothing is created.
10. **Root.** The public output is `prev_root`, `new_root`, and the batch commitment. The verifier accepts the batch only if the proof verifies for that output.

The circuit does not need to prove that the operator was fast, or that the UI showed the right book. It proves that the settled state is a legal successor of the previous settled state. See [15](./15-batch-proof.md).

## Public inputs and private witness

Public, or committed and checkable:

- previous root and new root
- batch id and sequence range
- mark commitments
- deposit and withdrawal totals
- proof bytes

Witness, not required as L1 storage:

- full order and fill list
- per-account margin snapshots
- session-key signatures
- book queues at each match

Privacy of size and side is a later phase. The first settlement circuit may keep position fields in the witness while the accepted root still binds the resulting balances. A later privacy circuit can hide those fields without changing the settlement interface: same roots, same deposit and withdrawal rules. See [17](./17-position-privacy.md).

## Verification and acceptance

```text
1. Batch builder closes the interval and publishes the batch commitment
2. Prover produces the STARK
3. Verifier checks the proof against prev_root and the commitment
4. On success, new_root becomes the accepted root
5. Settled balances are the balances under new_root
6. On failure, the root does not move. The matcher may rebuild the batch. It may not skip ahead
```

Acceptance is ordered. Batch `n+1` cannot be accepted before batch `n`. A rejected proof does not roll back matches that were never settled. Those matches remain unsettled until a valid batch includes them or the escape hatch uses the last accepted root.

Where the verifier runs:

| Stage | Verifier | L1 role |
| --- | --- | --- |
| Current Starknet path | Settlement contract or verified service that records the accepted root | Not yet the PQ base layer |
| Starknet L1 path | Proof checked, then the resulting balance updates authorized on L1 | Custody, deposits, withdrawals, forced exit |

L1 does not store the book. It stores or credits the asset movement that the accepted settlement implies: vault custody, user withdrawals, and the account authorization for those movements.

## Deposits

```text
user authorizes inbound transfer
  → transfer becomes final
  → batch includes deposit_id and amount
  → proof credits settled equity
  → trading equity available for new risk
```

Until the deposit is in an accepted batch, it is not trading equity and not withdrawable as exchange balance. A pending bridge or unconfirmed transfer stays outside the vault totals.

`deposit_id` is unique. Seeing it twice does not credit twice.

## Withdrawals

```text
user requests amount
  → check settled free equity, after position margin and resting locks
  → include withdrawal in a batch and prove the debit
  → user authorizes the L1 release with the PQ account, not the session key
  → funds leave custody
```

Session keys can trade. They cannot withdraw. Changing the withdrawal destination is also an account action, not a session action. See [02](./02-accounts-auth.md).

A withdrawal cannot use unmatched profit that exists only on the live matcher. Unrealized PnL is not withdrawable until it is realized and settled.

## Forced exit

If batches stop being accepted for longer than `escape_delay`, users leave from the last accepted root. The claim, valuation, delay, and payment rules are in [16 — Forced exit](./16-forced-exit.md).

```text
user submits forced withdrawal against the last accepted root
  → claim settled equity recorded for that account
  → delay window, aligned with L1 deliberation where applicable
  → pay if no valid newer root supersedes the claim under the escape rules
```

Forced exit pays from the last proven state. It does not pay from the operator’s latest unmatched book. Open positions in that proven state value at the last committed valid mark. The operator cannot block the claim by refusing to sign a new batch.

`escape_delay` is a published parameter. It gives a late honest batch time to land, and it gives the user a bounded wait. The delay is not an operator veto.

## Funding, liquidations, and insurance

These events settle in the same batches as fills.

- Funding uses the committed mark and index. If the mark was invalid, the batch cannot apply funding as if the mark were good.
- A liquidation fill is valid only if the proof shows the account met the liquidation test on the committed mark.
- Insurance credits and debits are public batch fields. A shortfall cannot be hidden by editing one account’s equity.

Disputes replay from the batch, the committed marks, and the previous root. A private matcher log is not the settlement record.

## Failure modes

| Failure | Settlement behavior |
| --- | --- |
| Matcher down | No new matches. Last accepted root remains. Escape clock can start |
| Prover down | Batches wait. Balances stay at the last accepted root |
| Invalid proof | Reject. Root unchanged |
| Mark invalid | Batch may include cancels and risk-reducing actions. It may not include new risk or liquidations on that mark |
| Deposit not final | Omit it. Do not credit early |
| Withdrawal exceeds free equity | Reject that withdrawal. Do not debit |
| L1 unavailable | Do not treat an unconfirmed L1 movement as settled custody |
| Operator omits a user’s exit | Forced exit from the last accepted root after `escape_delay` |

## Two tracks

The live product still uses current Starknet rails for deposits and withdrawals. The settlement interface stays the same on the native path: proven batches, then custody movement.

| Concern | Current rails | Native PQ path |
| --- | --- | --- |
| Trading authorization | Session key after login | Session key after the L1 account grants it |
| Deposit / withdraw auth | Current funds wallet | Starknet L1 hash-based authorization |
| Match validity | STARK batch proof | Same proof shape |
| Final asset movement | Current vault and bridge | L1 account and vault under PQ auth |
| Escape hatch | Last accepted CircuitX root | Same root, paid through L1 authorization |

Migration changes who signs custody. It does not change the batch, the proof statement, or the rule that unsettled fills are not withdrawable.

## Invariants

1. A fill is not withdrawable equity until its batch is proven and accepted.
2. Accepted roots advance in order. A failed proof does not advance the root.
3. The proof uses the marks committed in the batch.
4. Session keys cannot deposit, withdraw, or change the exit address.
5. Deposits credit once, and only after finality.
6. Withdrawals debit settled free equity only.
7. Forced exit uses the last accepted root, not the live matcher state ([16](./16-forced-exit.md)).
8. Conservation holds across deposits, withdrawals, fees, funding, PnL, and insurance.
9. L1 authorization proofs and CircuitX matching proofs stay separate statements.
10. The operator can delay settlement. The operator cannot make an invalid batch the accepted state.
