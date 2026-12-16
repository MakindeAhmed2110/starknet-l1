# Account transactions: implementation design

This document describes how the node authorizes account actions, queues delayed transfers
and applies policy changes. [WORKING_DESIGN.md](WORKING_DESIGN.md) describes the wider
protocol. Part 5 records the current formats and test cases. Rules marked **(open)** follow
the recommendations in part 7.

## Part 1. The model

### Triplet encoding

The sections through [Policy execution](#policy-execution)
describe the configurable policy types in `ledger_core`. The node uses the
[current account model](#current-account-model). Its signed action body
includes a signer set (section 5.1), and its stored `AccountDefinition`
holds key hashes (section 3.1).

A triplet occupies three bytes in order. The first byte says whether a
guardian must sign (0 or 1). The second is the exact number of distinct
owner keys required, from 0 through 12. Only a guardian can authorize an
action with zero owner signatures. The third byte is the base delay tag.
For example, `00 01 00` requires one owner and no delay, and `01 00 03`
requires the guardian alone and a two-hour delay.

The limit of 12 applies to logical keys in the new policy. Each can
supply one signature. The policy must reject a threshold above its
own key count. The current definition in section 3.1 still accepts
at most eight key hashes.

| Delay tag | Duration |
|---|---|
| 0 | Immediate |
| 1, 2 | 10, 30 minutes |
| 3, 4 | 2, 6 hours |
| 5, 6, 7 | 1, 2, 4 days |
| 8, 9, 10, 11 | 1, 2, 4, 8 weeks |

A transfer permits tags 0 through 8. A configuration change permits all
twelve. Unknown tags fail decoding. The library's `WatcherAlert` accepts
tags 3 through 9 for positive durations and 0 to clear. The node still
uses the three alert levels and automatic expiry in section 6.3.

A `TripletIndex` encodes a position from 0 through 5 in one byte.
The account policy determines which positions exist, whether a required
guardian is present and whether there are enough keys.

### Persistent watcher alerts

The configurable policy uses `WatcherAlert`. An idle watcher has no level
or timestamp. Once the sender has watcher authority, a strict increase
takes effect immediately. To lower or clear the level, the block timestamp
must reach the time the current level was set plus its duration, in exact
seconds. The transition rejects an early decrease and any unchanged
level, including a clear while idle.

Every positive change starts a new wait. A clear removes the timestamp.
For example, raising a two-hour alert to six hours at 11:00 allows a
decrease from 17:00. A decrease to two hours at 17:00 permits a clear
from 19:00. Without another transaction the alert stays at two hours.
This transition is independent of the current node's expiring alerts.

### Watcher history

The ledger library records strict increases for one watcher in
`WatcherHistory`. The caller supplies these histories when checking a
`PendingPolicyChange`. The storage layer can persist one `WatcherState`
per watcher address in `watcher_history` and restore it from block undo.
The running executor still uses expiring alerts in account records and
does not write the new rows.

Start with the inclusion timestamp plus the larger of the base delay and
the longest watcher duration at inclusion. A replacement takes a fresh
snapshot. Zero takes effect immediately. For positive waits, merge increases
from the authorizing policy's watchers in chronological order. Include
the request timestamp and stop at the time being evaluated. Ignore any
increase at or after the running deadline. Each earlier increase can extend
the deadline to the request timestamp plus the new duration.

For example, a request at 10:00 is due at 10:30. A raise to two hours at
10:20 pushes it to noon. A second watcher raising to six hours at 11:30
pushes it to 16:00. A raise at 16:00 cannot revive the request. Same-second
raises commute because only the largest eligible extension matters.
A watcher cannot lower a raise until its duration has elapsed, by which
time the extension it imposed on an earlier request has also elapsed.

`is_due` skips histories before the initial deadline. `pending_deadline`
includes eligible raises even before that deadline. Both skip histories once
two weeks have elapsed since the request or when the initial wait is zero
or at least two weeks.

Only a strict increase prunes entries older than 14 days, retaining the
exact cutoff, and appends the new entry. Lowering and clearing leave the
history intact. The encoding uses a one-byte count followed by up to 175
increases, each an eight-byte little-endian timestamp and a one-byte level.
The history alone takes at most 1,576 bytes. A policy naming six watchers
can require examining up to 1,050 increases.

The stored value starts with a one-byte presence flag for the current
alert. A present alert adds its eight-byte little-endian timestamp and
one-byte level. The history follows, for a maximum of 1,586 bytes in total.
A current level must match the last raise or be lower and set no earlier
than that raise allowed. Clearing a level keeps the history. A watcher
that has never raised an alert has no row.

A run of `k` increases between decreases or clears reaches at least the
`k`th positive level. That level must last at least `2 × k` hours before
a decrease or clear. Completed runs consume disjoint intervals, so at most
168 increases in completed runs fit in 336 hours. The last run adds at
most seven.

### Complete account policy

The new policy calls an account that publishes alerts a watcher. The current
node calls this role a watchtower. `AccountPolicy` checks the full proposal.
Encode these fields in order, up to 1,073 bytes. Each list starts with a
one-byte count. Each optional field starts with 0 for absent or 1 followed
by its value.

| Field | Rule |
|---|---|
| Logical keys | 1–12 in increasing order of first slot. No public key and scheme pair may occur twice, even in later slots. |
| Transfer triplets | 1–6 in configured order, each delay at most one week. |
| ChangeConfig triplets | 1–6 in configured order, with any valid delay. |
| Guardian | Optional address. Required if any triplet calls for a guardian. |
| Watchers | Up to six distinct addresses in increasing order. |
| Threshold as guardian | Optional one-byte count. Absence disables this role. |
| Threshold as watcher | Optional one-byte count. Absence disables this role. |

An owner count cannot exceed the number of logical keys. Each enabled
role requires between one and that many signatures. Reject identical
triplets in one list. The same triplet can occur in both lists.

Before installing the proposal, check the sender and network separately.
A sender can watch itself but cannot be its own guardian. Each logical
key needs an enabled slot, including keys beyond the signing threshold.

Only an absent configuration gives the initial policy. It has one
owner-only, zero-delay row for transfers and one for changes, no guardian
and no watchers.
It can guard another account with one signature. It cannot issue alerts.
The first stored policy replaces every field, including disabled roles.

### Policy transaction encoding

The ledger library encodes a `PolicyTransaction` as a `PolicyBody` followed
by the two signature lists below. The node still reads the format in
section 5.1.

The body starts with version (one byte), sender (32 bytes), nonce (eight
bytes), price and priority (16 bytes each). Integers are little-endian.
The next byte selects the payload.

| Tag | Payload |
|---|---|
| 0 | Transfer triplet index, then a one-byte count and up to 16 recipient and amount pairs. |
| 1 | ChangeConfig triplet index, then the complete proposed account policy. |
| 2 | Alert level as a delay tag. Zero clears the alert. |

Each index occupies one byte from 0 through 5. A decoded index can still
refer to a missing row. The decoder accepts all known delay tags. Only
0 and 3–9 are valid alert levels. The final body field is a metadata
flag, 0 for absent or 1 followed by 32 bytes.

Before signature and state checks, call `PolicyBody::check`. It requires at
least one transfer and a positive amount for every recipient, checks the
alert level, or checks the proposed policy against the sender and enabled
schemes. Checking whether the selected triplet exists needs the active policy.

The caller supplies the network ID. Hash its eight little-endian bytes
followed by the encoded body under `SNPQ/TX/POLICY/v0`. This domain keeps a
policy signature separate from a signer-set signature even if their hash
inputs would otherwise be identical. Both roles sign the same transaction hash.
Neither signature list contributes to it. The network ID takes no space on the wire.

A full configuration change with metadata has a 1,181-byte body.
With two counts and 24 entries of 17,121 bytes each, the signed
transaction occupies 412,087 bytes.

### Signatures under an account policy

The library checks each role in two stages. `RoleLists<Authorization>`
encodes the sender list followed by the guardian list. Encode each count in one
byte and each entry as the scheme tag, public key and signature. The
scheme fixes the byte lengths. Both counts are mandatory and neither
may exceed twelve. Two zero counts decode. They cannot authorize any
action because every valid rule requires at least one signature.

Within each list, require strictly increasing pairs of numeric scheme
tag and unsigned public key bytes. Signature bytes never break a tie.
`PolicyTransaction::verify_stateless` checks the body, derives the transaction hash
with the caller's network ID and verifies each supplied signature against
it. Check the sender before the guardian and stop at the first disabled
scheme or invalid signature. Positions start at zero in each list.
The signer lists omit signature bytes and preserve both roles and order.

`PolicyBody::authorize` reads the sender's active policy and looks up
the named guardian only when the selected row requires one. Check the
sender count first, then the guardian count. Return only the first
mismatch. Require exactly the selected row's owner count. A required guardian supplies
exactly its own guardian threshold. Otherwise its list must be empty.
An alert requires just the sender's watcher threshold. A disabled role
cannot sign. Neither role consults a second guardian.

Use each logical key at most once per account and accept only the slot
selected for it. A key shared by the sender and guardian needs an entry
in each list to count for both. An initial account must match the address
derived from its enabled key. These checks return the selected base delay
before any watcher delay applies.

### Replacing a pending policy

`PendingPolicyChange` schedules a complete proposal after authorization.
Look up both triplet indices in the active change list. A pending change
held by a watcher still occupies the slot. A change already in force
does not. The caller resolves that distinction before scheduling.

A shorter base delay can replace immediately. A longer base delay
cannot replace. For equal base delays, the new request must arrive at
least 300 seconds after the pending request, even across different
triplets or roles. Ignore elapsed time and watcher delays when ranking.

An accepted replacement starts its full wait and the next spacing
interval from its own inclusion timestamp. Record the greater of its
base delay and the longest active watcher delay at that point.
`initial_deadline` adds that delay to the request timestamp. A refusal
leaves the pending proposal intact.

### Policy storage

The library's `AccountPolicyState` encodes a full policy, a little-endian u64
cancellation count and an optional pending change. Until the first
configuration request, no row is needed, regardless of the nonce.
The first change is immediate and sets the count to one. Each later
accepted request increments it, even for an identical policy.

A pending change stores a full proposal, the signed change row index,
the request timestamp in Unix seconds and the initial effective delay.
Decode both policies with the same checked policy decoder. The index
refers to the stored policy. A delay above the base requires a watcher
and a valid positive alert level.

A read replays raises from the stored policy's watchers. At the resulting
deadline it returns the proposed policy with no pending change. Only the
next accepted request rewrites the row. The node still uses the account
model below.

### Policy execution

In `ledger_core`, `prepare_action` checks the verified signer lists against
the sender and any required guardian at the same block position. It returns
the new watcher row or policy row for an accepted alert or configuration
request. A pending policy blocks outgoing transfers until activation.

A configurable policy may name any watcher address. To issue alerts, the
watcher must enable `threshold_as_watcher` in its own policy. The whitelist
in section 6.3 applies only to the current account model below.

The library checks the transfer sum even when payment has to wait. The
longer of the signed row's delay and the current watcher levels determines
the wait. Under the configurable policy, a queued request requires only
the fee at admission and inclusion. It records the deadline and the
sender's cancellation count. An immediate payment also requires the
principal. The live node's request check in section 4.1 still requires
both amounts in either case.

For a due request, `release_decision` checks cancellation first. A higher
alert can postpone payment until the original request time plus the alert
duration. Otherwise the caller can attempt payment from the current balance.
These functions compute decisions without writing state. The node still
executes the account model below.

### Current account model

**Roles.**

| Role | What it is | Signs |
|---|---|---|
| Owner | The account's own keys, at their threshold | Transfers and config changes |
| Guardian | An account the owner names in its config. Optional | Co-signs transfers and config changes. Alone, only a recovery, if the owner enabled it |
| Watchtower | An account on the network's whitelist that the owner names in its config | Nothing of the account's. It raises its own alert |

The code calls the account policy its **config** or **definition**.

**Address and initial config.** For an address with no row in `account_configs`, the address
itself is the only authorized key hash. The threshold is one, the transfer and owner delays
are zero, recovery is off, and there are no guardians or watchtowers. This rule applies to
both the sender and any guardian it names. Rotating keys changes who may sign while the
address stays fixed.

A funded account can pay at nonce zero. It can also start with an owner-signed config change,
for example to install a guardian. The initial owner delay is zero, so the change is due at
its request. A later action in the same block already uses the new config. A first payment
leaves the initial config in force, so the owner can still install a policy at a later nonce.

**One kind of transaction, three actions.** A **transfer**, a **config change** or an **alert**, with a
sender and the sender's next nonce.

Every signer signs the hash of the body, including the **signer set**.

| Signer set | Signatures | Strength |
|---|---|---|
| `both` | The owner's keys at their threshold, and the guardian's at its own | 3 |
| `owner` | The owner's keys at their threshold | 2 |
| `guardian` | The guardian's keys at its own threshold | 1 |

**Three delays per account**, fields of its config:

| Delay | Applies to | Bounds, for an account with a guardian |
|---|---|---|
| `transfer_delay` | A transfer; a config change signed by `both` | `MIN_TRANSFER_DELAY` to `MAX_TRANSFER_DELAY` |
| `owner_delay` | A config change signed by `owner` | At least `transfer_delay`, at most `MAX_OWNER_DELAY`. Default 30 days |
| `recovery_delay` | A config change signed by `guardian` | "never", which turns recovery off, or at least `owner_delay` and at most `MAX_RECOVERY_DELAY`. Default 60 days |

**What each signer set may do**, for an account with a guardian:

| Action | `owner` | `both` | `guardian` |
|---|---|---|---|
| Transfer | Invalid | Valid; waits `transfer_delay`, longer under an alert | Invalid |
| Config change | Valid; due after `owner_delay` | Valid; due after `transfer_delay` | Valid if recovery is on; due after `recovery_delay`; changes the owner's key hashes and threshold only (6.2) |
| Alert | Valid: the sender's own keys | Invalid | Invalid |

An account with no guardian has one signer set, `owner`, for everything (6.1).

**Times.** Every time is a block's timestamp, in seconds.

- **Boundaries.** Something due at `T` is in force in every block stamped `T` or later. An alert that expires
  at `T` is active only in blocks stamped before `T`. Every rule is tested at `T - 1` and at `T`.
- **Exact seconds.** For a request at block timestamp `t` with delay `d`, the first eligible
  timestamp is `due(t, d) = t + d`. Zero delay takes effect in the same block. A request at 17
  with a two-hour delay is eligible from 7,217. This applies to transfers, reschedules,
  changes, replacement spacing and alert expiry. A block can arrive after the deadline.
  The maximum block timestamp leaves room for the longest delay (365 days).
- **Template reuse.** One second can change the eligible releases or the config in force.
  A producer can reuse execution results only for the same parent, selection and timestamp (4.5).

**Network parameters.** The node checks `DelayParams` when it builds the network configuration.
Devnets can use shorter delays than production.

| Parameter | Production value | Refused unless |
|---|---|---|
| `MIN_TRANSFER_DELAY` | 30 minutes | At least 1 and at most `MAX_TRANSFER_DELAY` |
| `MAX_TRANSFER_DELAY` | 2 days | At most `MAX_OWNER_DELAY` |
| `MAX_OWNER_DELAY`, `MAX_RECOVERY_DELAY` | 365 days | `MAX_OWNER_DELAY` at most `MAX_RECOVERY_DELAY`, which is at most 365 days: one constant of the code (`MAX_DELAY_BOUND_SECONDS`) |
| The alert steps (6.3) | 6 hours, 1 day, 7 days | At most 3 steps, the ones an alert's level can name, each at least 1, increasing, the longest at most 365 days (`MAX_DELAY_BOUND_SECONDS`). The longest is the requirements' `MAX_DELAY_PERIOD`, the most an alert holds a transfer, and may exceed `MAX_TRANSFER_DELAY` |
| The whitelist of watchtowers (6.3) | A list of addresses | |
| `MAX_CONFIG_CHANGE_TIP`, `MAX_ALERT_TIP` (6.4) | Open (question 15) | |
| `block_release_gas_limit` (4.2) | `block_gas_limit` | At least the weight of the heaviest transfer |

### Logical keys

The ledger defines the key format for account policies. The live account
format still stores key hashes. One logical key can supply one signature. It contains one or two slots
in the owner's preferred order. Encode the slot count in one byte, then
each scheme tag and its full public key. With the four current schemes
a slot takes 33 bytes. The two SHA2 variants share a hash function and
cannot occur together. The same rule applies to the two BLAKE2s variants.

Select the first enabled slot whose scheme is safe at inclusion. If every
enabled slot is unsafe, select the first enabled slot. A disabled slot
retains its position but cannot sign. A key with no enabled slot has no
selection. For example, a key with slots 4 then 2 uses 4 when both are
safe, 2 when only 4 is unsafe, and 4 when both are unsafe and enabled.

---

## Part 2. The queue of delayed transfers

### 2.1 The structure

**One ordered table, and nothing per account.**

| Table | Key | Row |
|---|---|---|
| `delayed_transfers` | release time (`u64`, big-endian) ‖ sequence number (`u64`, big-endian): 16 bytes | the transaction's hash (32), the sender (32), the time of the request (8), the sender's **cancel count** at the request (8), the number of records the request paid to create (1 byte: a transfer has at most `MAX_RECIPIENTS`, 16), and the transfers as the transaction carries them |
| `delayed_meta` | one row | the next sequence number (`u64`) |

A one-recipient transfer is 16 bytes of key and 130 of row.

- **Order.** By release time, a `due` time, then by sequence number. The sequence number is a counter of the
  state that starts at 0; a transfer takes its next value each time it is put in the queue, at its request
  and at each reschedule. Transfers that share a release time leave in the order they got it.
- **A transfer enters by its key and leaves at the head.** Nothing reads or removes a row in the middle.
  There is no index from a transaction's hash or from an account to its rows.
- **Cancelling writes nothing to the queue.** An account's config row holds a cancel count, a `u64` that
  grows by one each time the account starts a config change (3.5). A queue row carries the count it was
  requested under. A block that reads a row whose count is not the account's deletes it; the row is **dead**
  from the cancel until then.
- **Funds are not reserved.** A transfer's amounts stay in the sender's balance until its release, and a
  transfer the sender cannot pay at release is dropped. A cancel returns nothing.
- **No cap on an account's delayed transfers, and no cancel of one transfer.** Each row is paid for by its
  request, and gas bounds the queue (2.5).
- **It is on disk and nowhere else.** No index in memory and nothing to rebuild at a restart.
- **Undo** is the rule of item 27 unchanged: a block's undo record holds, for each row it wrote or deleted,
  the row as it was.

### 2.2 The operations

`StateStorage`, the overlay a block executes in (`BlockState`) and both implementations of `Storage` gain
these. `StateStorage` and both storages have the ordered read, as `first_delayed_transfer`, and the read of
the next sequence number; a write reaches a storage as a row of the state. The overlay has the three
operations, as `first_delayed_transfer`, `push_delayed_transfer` and `delete_delayed_transfer`, and no rule
calls them yet.

| Operation | Who calls it | What it does |
|---|---|---|
| `push_delayed(release_time, row)` | A transfer that waits (4.1) | Takes the next sequence number, writes the row |
| `first_delayed(from)` | The release phase, a template | The first row at or after the key `from`, with its key; from the lowest key it is the first row of the table. The key lets the overlay step past rows its own block deleted |
| `delete_delayed(key)` | The release phase | Deletes the row |
| Reschedule | The release phase | `delete_delayed`, then `push_delayed` with the later time |

The ordered read is the one new kind of read. The overlay merges the rows its block, and the blocks before it
that are still in memory, have written and deleted with what storage returns.

### 2.3 Complexity

`n` is the number of rows in the queue. A block's release phase examines `k` rows (4.1): it releases or
drops `d` of them and reschedules `s`, with `k = d + s`. A storage read or write is one descent of a
B-tree: `O(log n)` pages, 4 levels at 10 million rows and 5 at 100 million.

| Operation | Time | Storage writes |
|---|---|---|
| Insertion | `O(log n)` | 1 row; the counter once a block |
| Release phase of a block that examines `k` rows | `O(k log n)`: a read and a deletion for each row, on the pages at the head, and an insertion for each of the `s` reschedules | `k` deletions, next to each other; `s` rows at later keys; for each release, the sender's record and its recipients' |
| Reschedule of one, at the head | `O(log n)` | 1 deletion, 1 row |
| Cancel of all an account's transfers | `O(1)` | None on the queue; the account's config row |
| Memory beside the storage engine's cache; restart | `O(1)` | |
| Undo record of a block of `r` requests that examines `k` rows | `O(r + k)` queue rows: the key of each row written, the whole of each row deleted; and the account records a release changes | |

A release also reads the sender's config and account record and the records of the watchtowers the config
names, for the alert steps (4.1, step 4), and writes the recipients' records. The overlay keeps what a block
has read, so a block reads each of these rows from storage once, however many queue rows share a sender.

### 2.4 Measurements

Measured on redb on disk with a benchmark harness that is not in this repository. The load is blocks of
about 1,000 releases and 1,000 insertions, each with its undo record and a synced commit, on a virtual
machine with 4 virtual CPUs and 16 GB of memory. The harness writes redb directly, and the rest of a
release (config reads, credits) is in no number.

| Release times spread across the queue (the worst case) | 17.28 million rows | 100 million rows |
|---|---|---|
| Block p50 / p99 (ms) | 55 / 105 | 79 / 155 |
| of which queue operations p50 (ms) | 12 | 22 |
| Undo record (KB) | 192 | 192 |
| Peak memory of the process (GB) | 1.4 | 2.7 |
| Restart (s) | 0.00 | 0.01 |

- With one release time per block (every account on the same delay), insertions are appended at one place
  and a block takes 5 ms at the median.
- **Disk.** Size a node by 300 bytes a one-recipient transfer: a queue that grew block by block took 299,
  against 174 to 203 for one written directly at its steady state. Each further recipient adds 48 bytes to
  the row before the table's overhead. With the one-byte count, the key and row together take
  146 bytes for one recipient and 866 for sixteen. The measurements above predate this change.
- **Memory.** When the table does not fit the page cache, each insertion at a spread place reads a leaf from
  disk: up to 1,000 reads a block.
- A row per account beside the queue (for a cap, reserved funds or a cancel by hash) more than doubled the queue
  operations and the bytes written. That is the cost of deciding any of the three in 2.1 the other way.

### 2.5 What bounds the queue

- **Gas.** A transfer that waits pays for its row at its request (4.2). A transfer names at least one
  recipient (4.2), so the cheapest request is to one existing record: 73,128 gas at the placeholder
  costs, and a block of 30,000,000 gas takes 410.
- **The longest wait.** The scheduled release time is at most
  `max(MAX_TRANSFER_DELAY, the longest alert step)` seconds after the request (6.3).
  With production's values, the longest step of 7 days is the larger, so the rows that are not due yet
  are at most 7 days of full blocks of requests: about 24.8 million at the costs and
  blocks of 10 seconds (410 × 8,640 × 7). Rows that are due and that the release budget has not reached (4.2) come on top.
- **No cap on the whole queue (open, question 34).** If the bound is too high, the lever is the cost of a
  delayed row.

---

## Part 3. The config change

### 3.1 The config

| Field | Value |
|---|---|
| Owner | One to eight key hashes and a signing threshold |
| Delays | `transfer_delay` and `owner_delay` in seconds, and `recovery_delay` in seconds or "never" |
| `guardian` | An optional account address |
| `watchtowers` | Up to eight addresses (6.3) |

- **Bounds** are checked on each config change against the network's
  parameters (part 1). With a guardian: `MIN_TRANSFER_DELAY ≤ transfer_delay ≤ MAX_TRANSFER_DELAY`,
  `transfer_delay ≤ owner_delay ≤ MAX_OWNER_DELAY`, and `recovery_delay` is "never" or
  `owner_delay ≤ recovery_delay ≤ MAX_RECOVERY_DELAY`. With no guardian the lower bound
  `MIN_TRANSFER_DELAY` falls, `transfer_delay ≤ owner_delay` still holds, and `recovery_delay` must be
  "never" (6.1).
- An account names neither itself as its guardian nor itself among its watchtowers, and names only
  watchtowers on the network's whitelist.
- The original public key hash remains the address through every config change.

### 3.2 The state: one slot

`account_configs`: address → the config, the cancel count (2.1), and the **pending change** or none.

The account record (balance, nonce and alert) and the config row are independent. Funding an
address or sending a payment creates no config row. Until the first accepted config change,
reads return the initial config with cancel count zero and no pending change. That change
creates the row under the usual rules of 3.3, including the increment of the cancel count.
Reverting it removes the row and restores the initial config implicitly.

| Field of the pending change | |
|---|---|
| `change` | The fields the change names, as its transaction carries them: `DefinitionChange`, each field present or absent. Empty for the trivial change (3.7) |
| `signer_set` | `both`, `owner` or `guardian`: who signed it |
| `requested_at` | The timestamp of the block that included it |

- An account has at most one pending change.
- **The time it is due is computed, not stored.** Its **own due time** is `due(requested_at, delay)`, where
  `delay` is the stored config's `transfer_delay` for `both`, `owner_delay` for `owner` and
  `recovery_delay` for `guardian`. The stored config is the config in force at the request: a change that
  was due is folded in before the slot is written (3.3, step 7). An alert can hold it past that time (3.6).
- **Only the fields it changes are stored**, not the config it gives. The stored config cannot move while a
  change is pending, so the config the change gives is the same at the request, where it is checked, and at
  every later read.
- The hash of the requesting transaction is not in the state.

### 3.3 A config change, step by step

The sender pays the fee and uses its next nonce (item 30 of the working design).

1. **Body.** It names its signer set and the fields it changes. A change that names no field is valid: the
   **trivial change** (3.7). So is one that sets a field to the value it already has. A `guardian` change,
   a **recovery**, may name the owner's key hashes and threshold and no other field (6.2).
   These restrictions are checked on the body alone.
2. **The sender's config in force is computed** (3.6). Everything below uses it.
3. **Signers.** They are the signer set's (part 1). `both` and `guardian` are invalid on an account with no
   guardian. `guardian` is invalid when `recovery_delay` is
   "never".
4. **The resulting config** must satisfy the bounds in 3.1 after applying the changed fields.
5. **Against a pending change that is not due** (3.4): invalid when its signer set is weaker than the pending
   change's, and when it is the same and the block is stamped before the end of the spacing.
6. **Limits and fee.** Invalid when its
   priority fee per unit of gas is above `MAX_CONFIG_CHANGE_TIP` (6.4). The fee is the sender's, whoever
   signed, and the transaction is invalid when the sender's balance does not cover it. Its gas
   is the base and the bytes of the config it gives, at the cost of a definition byte.
7. **Effects**, once every check has passed. Steps 1 to 6 write nothing: a transaction that fails one is not
   in a block and pays nothing.
   - The sender pays the fee.
   - If the slot holds a change that is due, it is folded in first: the stored config becomes the config in
     force. This is the only time a stored config is rewritten (3.6).
   - The cancel count grows by one (3.5).
   - The slot is written: the change, the signer set, `requested_at` = the block's timestamp. A pending
     change that was there is replaced.

There is no special case for a delay of zero, which only an account with no guardian can have. Such a
change's own due time is `requested_at`. With no alert holding it (3.6), it is in force for every read from
its transaction on, later in the same block included. An alert of one of the account's watchtowers that was
raised in an earlier block and is active holds it, like any change, until the alert expires.

### 3.4 Replacing a pending change

**A new change replaces the pending one when its signer set is at least as strong, and is invalid otherwise.**

| Pending change signed by | New change signed by | Result |
|---|---|---|
| `guardian` | `guardian` | Replaced, once the spacing has passed |
| `guardian` | `owner` or `both` | Replaced |
| `owner` | `guardian` | Invalid |
| `owner` | `owner` | Replaced, once the spacing has passed |
| `owner` | `both` | Replaced |
| `both` | `guardian` or `owner` | Invalid |
| `both` | `both` | Replaced, once the spacing has passed |

- **The spacing.** A change that replaces a pending change of the *same* signer set is invalid in a block
  stamped before `due(requested_at, MIN_TRANSFER_DELAY)`, with the pending change's `requested_at`. A
  stronger signer set replaces at once. It applies on every account, against any pending change that is
  not due, and holds whoever has one key to one change per `MIN_TRANSFER_DELAY`, each paid by the account
  (6.4), wherever a change waits at least that long. A change whose delay is below `MIN_TRANSFER_DELAY`,
  which only an account with no guardian can have (6.1), is out of the spacing once it is due and no
  alert holds it (3.6): that account's one key can change its config that often.
- **A replacement starts its own delay.** Its `requested_at` is its own block's and its delay is its own
  signer set's. Nothing is carried over from the change it replaces.
- **Once a change is due the slot counts as empty**: any signer set may start the next one, and the spacing
  does not apply.
- An invalid change is not in a block. The pool refuses it with a reason of its own (4.4).

### 3.5 A config change cancels pending transfers and blocks new ones

- **Cancel.** Starting a config change, of any signer set and whether or not it replaces another, adds one to
  the account's cancel count. Every delayed transfer of the account in the queue is dead from that
  transaction on, and is deleted when a block reads it (4.1).
- **Block.** A transfer of an account is invalid while the account has a pending change that is not due. The
  first transfer in a block stamped at or after that time is checked under the config the change gave (3.6).
- A `guardian` change cancels and blocks like the other two: one rule for the three signer sets.
- Alerts are not blocked, nothing about an alert is canceled, and transfers the account receives are not
  affected.

### 3.6 The config in force

Nothing happens when a pending change becomes due, and nothing ever applies it. **The config in force is a
function of the account's config row, the records of the watchtowers the stored config names, and a block's
timestamp:**

- the stored config, when the slot is empty or its change is not due at that timestamp;
- the stored config with the change's fields replaced, when the change is due.

**A pending change is due** at a timestamp that has reached its own due time (3.2), unless an alert **holds**
it. An alert holds a change while it is active (6.3), if it is of a watchtower the stored config names and
it was raised in a block stamped before the change's own due time.

- Without the hold, a `both` change is due after `transfer_delay`, 30 minutes at the least. It could name no
  watchtower, and so undo in 30 minutes the wait an alert puts on transfers.
- The hold ends when the alert expires. Because it was raised before the change's own due
  time, it ends less than one maximum alert duration after that due time. The
  longest step may exceed `MAX_TRANSFER_DELAY` (6.3): with production's values, a change can be held almost
  7 days past its own due time.
- **When the watchtowers' records are read.** Only for a row whose slot holds a change, at a timestamp from
  the change's own due time to less than the longest alert step of the network after it: no
  alert raised before the own due time can be active later. Then it is one point read per watchtower the
  stored config names, 8 at most. Every other computation of the config in force reads the config row
  alone. The wait of a transfer is apart from this: at its request and at its release it reads the records
  of the watchtowers the config in force names (4.1, step 4). So is the API's report of a pending change
  (4.4), which reads the records of the watchtowers the stored config names, at any time, to say whether
  an alert holds the change and until when; it decides no rule.
- An alert raised at or after the change's own due time holds nothing. So a change that is due stays due:
  an alert that holds was already active when the change's own due time came, an active alert keeps the
  time it was raised (6.3), and it only ends.

Rules:

- **Reads never write.** A read of a config writes no row, whoever reads. A block's timestamp is above its
  parent's, so a change due in one block is due in every block after it. Nothing is written when a change
  becomes due, so a revert across that time restores nothing for it. What a revert does restore is what
  blocks wrote: the config row of a request and the record of an alert, and the function then gives the
  earlier answer.
- **Every read of a config goes through the function**: in a block's execution, in a template, in admission
  and in the API. That covers the sender's config for any action, the guardian's config when its keys sign a
  `both` or `guardian` action of an account it guards, and the sender's config in the release phase (4.1).
  The type that holds a config row gives the stored config to no rule outside its module; the API's
  stored-config field (4.4) reads it for display only.
- **The row is rewritten only when the account's next change is requested** (3.3, step 7). A transfer, a
  release and an alert never write a config row.
- **The transaction that finds a change due is checked under the new config.** Keys that were replaced sign
  nothing in a block stamped at or after that time; a transaction signed under the old config fails in a
  producer's template and the pool drops it (4.5).

### 3.7 No cancel transaction, and the trivial change

- **Cancellation.** An account cannot cancel just one transfer. A config change that names
  no fields leaves the policy unchanged and has the usual effects of a config change.
  - it cancels all the account's delayed transfers (3.5);
  - it replaces a pending change of a weaker signer set, or of its own after the spacing (3.4), which is how
    a pending change is withdrawn;
  - it blocks new transfers for its delay, and then leaves the config as it was.
- A change that names fields but gives the same config is valid and does the same.

### 3.8 Cases worth a test

`T` is the change's due time. Assume no alert unless the row says otherwise.

| Case | Outcome |
|---|---|
| A transfer in the block after a `both` change started | Invalid until `T` |
| A transfer in a block stamped `T - 1`, and in one stamped `T` | Invalid; valid under the new config, and the config row is not written |
| An `owner` change while a `both` change is due | Checked under the config in force, so against the new owner keys. It folds the `both` change into the stored config and starts a new pending change |
| A second `owner` change one second before the end of the spacing, and at it | Invalid; replaces |
| A `both` change one block after an `owner` change | Replaces at once; the cancel count grows twice |
| Two changes of one account with a zero delay in one block, and no alert | The first is in force for the second, which is checked under it and replaces nothing |
| A change with a zero delay while an alert raised in an earlier block is active | Not in force in its block: held until the alert expires, and transfers are blocked until then |
| A `both` change whose guardian has a due change of its own | The guardian's config in force is the new one: its old keys do not sign. The guardian's row is not written |
| A change that removes the guardian, and sets `recovery_delay` to "never" as an account with no guardian must (6.1) | Signed by `both`, due after `transfer_delay`; or by `owner`, due after `owner_delay` |
| A change that shortens a delay | Waits the current delay; the shorter one counts from the time the change is due |
| A `guardian` change with `recovery_delay` "never" | Invalid |
| A delayed transfer read after its account's change started | Dropped as canceled, whether the change is pending, due or replaced |
| A reorg that removes the block of a change | The undo record restores the config row: slot, cancel count and config |
| An alert raised before a change's own due time, and still active at it | The change is not due until the alert expires; a transfer stays blocked until then |
| An alert raised at a change's own due time, or after it | Holds nothing: the change is due |
| An alert that holds a change and rises to a longer step | The hold lasts to the new expiry, counted from the time the alert was first raised |
| A reorg across `T` | Nothing to restore: no row was written when the change became due |

---

## Part 4. What a block does with the queue

### 4.1 The release phase

A block's execution starts with it, before the block's first transaction, on the state its parent left. With
`now` the block's timestamp and `budget` starting at `block_release_gas_limit` (4.2):

1. Read the first row of the queue. If there is none, or its release time is above `now`, the phase ends.
2. If the row's weight (4.2) is above `budget`, the phase ends. Otherwise subtract it.
3. Read the sender's stored config row and compute the config in force (3.6). An initial account
   pays immediately, so every queued transfer must have a sender with a stored policy. If the row
   is missing, fail the block with `BrokenInvariant::DelayedTransferSenderHasNoConfig`. Falling
   back to the initial config here would hide inconsistent state.
   If the queued transfer’s cancel count differs from the account’s, delete the row: outcome **dropped, canceled**. Go to 1.
4. Compute the release point: `due(requested at, wait)`, where `wait` is the longer of the
   `transfer_delay` of the config in force (step 3) and the longest alert step active at this block among
   the watchtowers that config names (6.3). If it is
   above `now`, delete the row and write it under the release point with the next sequence number.
   This **reschedules** the transfer without a final outcome. Go to 1.
5. If the sender's balance is below the sum of the transfer's amounts, delete the row: outcome **dropped,
   insufficient funds**. Nothing is paid, not a part. Go to 1.
6. Debit the sender, credit each recipient, creating the records that do not exist, and delete the row:
   outcome **released**. Go to 1.

- The phase is a function of the parent's state and the block's timestamp. Nothing in the block's body is
  for it. It runs before the transactions, so an alert or a config change in a block acts on the releases of
  the next block on.
- What is ready and not reached stays as it is and is first in the next block.

**The request.** A transfer whose wait is not zero is a transfer that waits:

- it is valid only when the sender's balance covers its fee at that block. Its amounts are not held
  against the balance then, whatever they are and whatever the account's other waiting transfers
  promise: a transfer of 200 from an account that holds 100 enters the queue. Nothing is reserved (2.1),
  and the release checks the amounts (step 5);
- it writes its row under `due(timestamp, wait)`, with `wait` as in step 4: an alert that is active at the
  request counts at the request;
- it pays its whole fee in this block, the weight of its release included (4.2).

A transfer whose wait is zero pays in its block, and never enters the queue; only an account with
no guardian can have one (6.1). It is valid only when the sender's balance covers its fee and its
amounts at that block.

### 4.2 How many a block releases

- **Weight.** A delayed transfer of `n` recipients, of which `c` had no record at the request, has the weight
  `DELAYED_ROW_GAS + n × BALANCE_CHANGE_GAS + c × RECORD_CREATE_GAS`: 20,500 for one existing recipient,
  40,500 for one new one and 348,000 for 16 new ones, at the placeholder costs. `c` is in the row. `DELAYED_ROW_GAS` covers the row's write and deletion
  and the sender's debit at the release.
- **A transfer names at least one recipient.** A transfer action with an empty list is refused with a
  typed failure, whatever the account's delay: it would move nothing, and a row lighter than one
  recipient's would raise the two bounds of 2.5 and of the limit below.
- **The request pays it.** The gas of a transfer that waits is the base plus exactly this weight, at the
  prices of the request's block. A release, a reschedule and a drop charge nothing.
- **The limit is a budget of its own**, `block_release_gas_limit`, a consensus parameter equal to
  `block_gas_limit`: at 30,000,000, up to 1,463 releases a block of the lightest transfer. A network is
  refused unless the limit is at least the weight of the heaviest transfer.
- **The header's `gas_used` and `block_gas_limit` keep their meaning**: the gas of the block's transactions.
  Releases do not crowd transactions out of a block and do not move the base price.
- **The phase stops at the first row that does not fit.** It does not look past it for a lighter one.
- **Every row examined counts its whole weight**, whether it is released, rescheduled or dropped.
- **The budget bounds a block's work, not how late a transfer is.** A transfer is released by the block in
  which the weight of the due rows ahead of it has been worked through. Whoever pays for many transfers due
  at the same time makes the releases after them late, never early and never lost; the API reports a null
  outcome until the release phase records a final result (4.4).
- **A reschedule is work its request did not pay for.** A row is rescheduled only to the release point of a
  longer alert step, so at most once per step of the network's table. A change of `transfer_delay`
  reschedules nothing: every config change raises the cancel count (3.5), so a row that reaches step 4
  was requested under the config in force.

### 4.3 The header and the block hash

**The body does not change.** No released transfer is listed or carried in a block: every node derives them.

**The header gains one field: `release_commitment`, 32 bytes.**

- The Merkle root covers final releases in examination order. It uses the transaction list's
  tree shape (`starknet-pq-p2p/src/merkle.rs`) with separate leaf, node and empty-list tags.
  Each leaf contains the original 32-byte transaction hash followed by one outcome byte,
  `0x00` for accepted or `0x01` for rejected. All other tags are invalid.
- A reschedule changes the schedule and contributes no leaf. A block with only
  reschedules has the empty-list root. Both rejection reasons produce the same tag.
- A node rejects a block whose commitment disagrees with the final outcomes it derives.
  The header cannot distinguish a difference confined to schedules or rejection reasons.
- The block hash covers the header, so it covers the field. `BlockHeader::ENCODED_BYTES` is 172.
- A path proves that an outcome is in the list, and nothing about its position: the header does not carry
  the number of leaves.

**Fast sync (section 8).** A released transfer was authorized at its request, which the proof covers like any
transaction. A release needs no signature, no record and no proof entry.

### 4.4 The API

**`spq_getBlock`** gains:

- `release_commitment`: the header's field.
- With `releases: true`, the `releases` array has one entry per leaf in commitment order.

  | Field | Meaning |
  |---|---|
  | `tx_hash` | Original transaction hash |
  | `outcome` | `accepted` on payment or `rejected` on cancellation or insufficient funds |

- Each canonical transfer entry reports its inclusion effect (`paid` or `delayed`).
  The entry omits the initial deadline. Read the current `delayed.release_time` from
  `spq_getTransactionStatus`, including after a reschedule.

The local `block_releases` row keeps every examined hash and its effect, including new deadlines.
This lets disconnect remove the block's status entries and restore the queue atomically. The
queue keeps the sender. The RPC returns `[]` for genesis and `null` for blocks off the current
chain. A missing row on the canonical chain above genesis is an internal error.

**`spq_getTransactionStatus`** reports the canonical chain at one tip. A transaction outside
that chain returns `tip` and `inclusion: null`, including while it is in the pool or waiting
cache. Submission still reports the local admission result.

An included transaction has an `inclusion` with the original block hash, height, zero-based
position and depth. The separate `delayed` field is null for an immediate transaction.
A delayed transfer keeps its last scheduled `release_time` even after a final outcome.
While pending, `outcome`, `reason` and `release_block` are null. The final block gives
`accepted` on payment or `rejected` with reason `canceled` or `insufficient_funds`.
The release block has its own hash, height and depth. Both depths count from the respective
block through the same tip, inclusive.

- **The status index.** Each canonical block that requests or examines a delayed transfer
  contributes an entry keyed by transaction hash and block hash. A request stores tag 0 and its
  initial release time as a little-endian `u64`. An examination stores tag 1 and the local
  release effect. Read these entries in chain order to recover the last scheduled time and
  any final outcome. This lookup reads neither the queue nor the sender's configuration.
- **Cancellation.** A config change immediately prevents payment. The outcome stays null
  until a release block records `rejected` with reason `canceled`. Disconnecting that
  block clears the outcome, reason and release block. If the config change remains on
  the chain, the transfer still cannot pay.
- No Merkle path is served. A client that does not trust its node computes one from the block's `releases`.

**`spq_getAccount`** always returns a `config` object. The `exists` flag reports whether the
address has an account record. Even when `exists` is false, the wallet can read the initial
policy. With no config row, `stored` and `in_force` both show that policy, `cancel_count` is
zero, `pending_change` is null and `transfers_blocked` is false.

The response includes the stored config, the cancel count, the pending change (the fields it changes,
its signer set, `requested_at`, its own due time, whether an alert holds it and until when, whether it is
due), the config in force at the tip, whether transfers are blocked: whether a pending change is not due,
and the account's own last alert (its level, when it was raised and when it expires), for a wallet to show a
watchtower's alert and when it expires. While it is active, a transfer of an account that names the
watchtower waits at least the alert's step from its own request, and the account's pending change is held
until it expires when the alert was raised before the change's own due time (6.3).

**Refusals.** An empty transfer list gives `EMPTY_TRANSFER_LIST` (15) and a zero amount
gives `ZERO_TRANSFER_AMOUNT` (16). Both fail before state checks. Overflow in transaction
validation gives `ARITHMETIC_OVERFLOW` (14). None of these carries `error.data`.

The RPC also distinguishes transfers blocked by a pending change, weaker replacements,
early replacements, disallowed signer sets, excess priority, unlisted watchtowers,
self-references, invalid alert levels, alerts that fail to increase the active level,
and recovery requests when recovery is disabled.

### Configurable policy replacement in the pool

Compare two valid requests with the same sender and nonce. Recheck the pooled
request at the same tip and timestamp before comparing. A stale request
does not compete. Check the incoming request's own priority cap at admission.

`ReplacementBid` gives ChangeConfig precedence over Alert and Alert over
Transfer. Between transfers or between configuration changes a shorter
base delay wins regardless of fees. Watcher holds never affect this order.
A lower-ranked action or longer delay loses. Spacing applies only to changes already included on chain. It does not
govern a pair in the pool. The live signer rules use the minimum transfer
delay for spacing (3.4).

For equal delays or two alerts, require the full increase in both price
and priority. For each field, the minimum is the old value plus the larger
of one and the percentage increase rounded up. If either minimum exceeds
the integer range or the required priority exceeds the cap, replacement
is impossible. Equality at the cap is allowed. A bid below an attainable
minimum misses the margin.

### 4.5 The pool, admission and templates

These rules govern local node policy.

- **The pool takes all three actions**, transfers that wait included, one transaction per account.
- **Admission checks a transaction against the tip's state, with no release phase**, before it verifies the
  signatures. It misjudges a transaction whose validity the next block's timestamp or release phase
  changes. A release in the next block that debits the sender: a transaction it makes unpayable is
  admitted and fails in the template. A release there that credits the sender, from another account's
  transfer: a transaction it would make payable is refused. A sender's pending change that becomes due in the
  next block, or whose hold ends there: a transfer it unblocks is refused, and a transaction signed under
  the replaced config is admitted and fails in the template. The wallet offers a refused one again a
  block later.
- **A stronger signer set wins the account's place in the pool.** A transaction of the same account and
  nonce signed by a stronger signer set replaces the held one whatever the prices. Otherwise both
  the price and priority fee must rise by at least `replace_bump`.
- **A pool transaction that fails in a template is dropped**, unless it failed only because it did not fit
  the block's gas.
- **A template runs the release phase and then its selection.** Reuse that result only with
  the same tip, ordered selection and exact block timestamp.
  - What is kept is what the block holds and what its header carries: the transactions of the selection
    that it includes, its gas, and `release_commitment`.
  - **No state is kept.** What a block's own requests store depends on its exact timestamp (part 1), and a
    block found on a template is executed with the timestamp of its header, like any block.

---

## Part 5. Implementation and tests

### 5.1 Transaction format and gas

An action body starts with version 1, then the network, sender, nonce, price, priority,
signer set and action, and ends with its optional metadata (`WORKING_DESIGN.md`, item 36).
The version byte is part of the signed hash under `SNPQ/TX/ACTION/v0`. The decoder rejects
unknown versions. The transfer count occupies one byte in the signed body and in the delayed
transfer row. Reject a count above 16 before reading the list. The maximum body is 885 bytes.

An immediate transfer to one existing account with one signature and no metadata has a
133-byte body. It costs 53,128 gas at any nonce. Metadata adds 32 bytes and 512 gas.
Creating a recipient record adds 20,000 gas. For a transfer that waits, section 4.2
explains how the request pays for release.

### 5.2 Node and wallet

Genesis funds the original key hashes. Even-indexed devnet accounts can pay immediately.
The owner of an odd-indexed account installs its delays and guardian at nonce zero. The
demo wallet offers **Set up guardian** for this change. Once the policy is in force, the
owner and account 0 co-sign payments. Account 0 can sign without having sent a transaction.

The wallet reads the ordered wire IDs from `spq_getNetwork.schemes`.
For funded index `i` and `k` enabled schemes, derive key `floor(i / k)`
using scheme `schemes[i % k]`. The global index determines the account
policy and account zero is still the guardian of odd accounts. When
creating a new key, the wallet can choose its own enabled scheme.

The demo wallet warns when the list of versions in `spq_getNetwork.tx_versions` omits
the version it signs (1). Each decoded body in `spq_getBlock` reports its own `version`.
The wallet reads the policy through `spq_getAccount` (4.4). Peers speak protocol 1 and
nodes store the chain in storage format 1.

### 5.3 Authorization and recovery checks

- Check the encoded body, its hash and the signer set against fixed values, with no
  metadata and with some. Reject a mismatched authorization, an unknown version, a
  truncated body and a malformed metadata field.
- Check that a transaction with metadata leaves the same state as one without, but for
  the fee of its bytes and its own hash.
- Exercise the initial policy with a first payment, a first config change and a guardian
  with no config row. Revert the change and check that the row disappears.
- Check a guardian-only recovery with recovery enabled and disabled. Reject changes to
  fields other than the owner's key hashes and threshold. Check the old and new keys on
  both sides of the due time, including a change held by an alert.
- Verify the authorization proof against its pinned keys and the transaction hashes and
  signer key hashes derived from the same inputs.

### 5.4 Queue and execution checks

- Property: applying a block and undoing it leaves the state as it was, with a queue, reschedules and config
  changes in the generated blocks, and with timestamps on both sides of a time a change is due.
- Property: a block changes the total supply by the reward minus the burned fees; releases move amounts and
  create or destroy none.
- Property: the release phase of any state and timestamp never exceeds its budget and never releases a row
  whose time is above the timestamp or whose count is stale.
- Property: once the config a change gives is in force, it stays in force at every later block until
  another change replaces it, with alerts raised, rising and expiring among the blocks.
- Check releases a second before the deadline and at the deadline on the same parent state.
  A change of timestamp alone can change the release commitment.
- Differential: both `Storage` implementations on the ordered read.
- A transfer with no recipient is refused with its typed failure and writes nothing; one with a single
  recipient is accepted.
- The release phase stops at the first row that does not fit: with a heavy due row first and a lighter one
  behind it, on a budget below the heavy row's weight, nothing is released.
- A due row whose sender cannot pay the amounts pays nothing. The commitment records
  `rejected` and the status index records `insufficient_funds`.
- A transfer that pays in its block is accepted when its balance covers the fee and the amounts
  exactly, and refused a unit short. A transfer that waits is accepted when its balance covers the
  fee exactly, whatever its amounts, and refused a unit short.
- The trivial change is valid, raises the cancel count and blocks transfers; a queued transfer it cancels
  is dropped at its release time.
- Each row of 3.4 and 3.8, at the boundary: the last second before the time a change is due or the spacing
  ends, and that time itself.
- A broken invariant, on a state seeded to break it: a queue row whose sender has no config row gives the
  typed error and writes nothing.
- An alert: active at the request and counted in the row's release time; raised after the request and found
  at the release, which reschedules; expired before the release, which does not; a second, longer step,
  which reschedules once more; a step equal to the active one and one below it, refused; a level that
  names no step, refused; an address off the whitelist, refused. A row that has already waited the active
  step when a block reads it is released, not rescheduled, and no row is rescheduled twice under one step.
- The boundaries in time, each at the last second before and at the second itself: a row whose release
  time is the block's timestamp is examined, and one a second later is not; in a block stamped at an
  alert's expiry the alert is not active, so a ready row is released and not rescheduled, and a change it
  held is due.
- The spacing: a second change of the same signer set refused inside it, a stronger one accepted inside it.
  Against a zero-delay change that an alert holds, a second change of the same signer set is refused in a
  block stamped before both the hold's end and `due(requested_at, MIN_TRANSFER_DELAY)`, and accepted from
  the earlier of the two, in one case where the hold ends first and one where the spacing does.
- A priority fee at the cap accepted, and one above it refused, for a config change and for an alert.
- Check exact roots for the empty list, one payment and an odd number of final outcomes.
  A reschedule alone gives the empty root. A proof fails for another hash, outcome or header.
- The flow on a running devnet (`scripts/verify-devnet.sh`): a delayed transfer that is
  released, one that is canceled by a trivial change, one that is dropped for funds.

---

## Part 6. The rest of the guardian and delay rules

### 6.1 Accounts with no guardian

- One signer set, `owner`. A transfer waits `transfer_delay`, a config change `owner_delay`.
  `recovery_delay` must be "never".
- `transfer_delay ≤ owner_delay` holds as on every account, so an `owner_delay` of zero has a
  `transfer_delay` of zero.
- **Neither delay has a lower bound (open, question 12).** Zero is allowed: with no alert active, the
  transfer pays in its block and the change is in force from its own transaction on (3.3). An active alert
  of a watchtower the account names makes the transfer wait (6.3) and holds the change (3.6). The upper
  bounds of part 1 hold.
- **The first guardian** is set by a config change like any other, after the account's own `owner_delay`.
  The config it gives must meet the bounds of an account with a guardian.
- A guardian is an account. Its own keys, threshold and rotation are its own config; an account it guards
  names its address and is not touched when it rotates.
- **The guardian's signers are checked under the guardian's own config in force.** A guardian with no
  config row has its initial config: the one key whose hash is its address, at threshold 1
  (`AccountDefinition::initial`). So a guardian whose address is the hash of one key, and that never sent a transaction, signs with
  that key.

### 6.2 Recovery

- A `guardian` change is valid only when `recovery_delay` is not "never", and may replace the owner's key
  hashes and threshold and nothing else. It cannot change the guardian, the delays or the watchtowers, so
  these stay as the owner set them: a guardian acting alone cannot name another guardian, shorten the
  delay of its next recovery, or drop the watchtowers whose alerts hold a change. Recovery is for the
  owner's keys, and only they move.
- It cancels the account's delayed transfers and blocks new ones, like every change (3.5).
- The account pays its fee. The spacing holds a guardian to one recovery change per `MIN_TRANSFER_DELAY`
  (3.4); the owner ends it with an `owner` change, which the guardian cannot replace, and should name the
  new guardian in that same change.
- **The guardian may replace its own pending recovery** once the spacing has passed, as the owner may
  replace its own pending change: a guardian that named a wrong key corrects it without waiting for the
  owner. The replacement starts its own `recovery_delay` (3.4). The trivial change withdraws a pending
  recovery the same way, and blocks transfers for its own delay like every change.

### 6.3 Watchtowers and alerts

- **The steps are a table of the network**: the `AlertDelays`, a network parameter, of at most 3
  durations, since an alert's level is encoded as 1 to 3, each at least 1, increasing, the longest at most 365 days. The longest step is the most an alert can make a transfer wait after its request (`MAX_DELAY_PERIOD` of the requirements). It is not bound by `MAX_TRANSFER_DELAY`: an alert may hold a transfer longer than its owner could set. An alert names a step by its level, never
  a duration, and one whose level names no step of the table is invalid.
- **The whitelist is a parameter of the network**: the addresses that may raise an
  alert. An alert from any other sender is invalid, and a config may name only addresses on it.
- **A watchtower's record holds its level and the time it was raised.** The alert is **active** from the
  block that raised it and expires at `due(raised at, the step)`. An alert that rises while it is active
  keeps the time it was raised, so only its step, and with it its expiry, moves.
- **It only rises.** An alert action is valid when its step is above the watchtower's active step, or when
  no alert is active. Nothing lowers one; it expires.
- **An alert step is a wait each transfer serves from its own request**, not a freeze. While an alert is
  active, a transfer of an account whose config in force names the watchtower has the release point
  `due(requested at, max(transfer_delay, the step))`. With several watchtowers the longest active step
  counts.
- **It counts at the request and at the release.** A transfer requested while an alert is active is queued
  under that release point from the start. One requested before is rescheduled if the alert is active when
  a block reads it as ready and its release point under the alert's step is above that block's timestamp
  (4.1, step 4); a row that has already waited the step goes on to its release. One requested before the
  alert and due after it expired is not delayed.
- Raising an alert writes the watchtower's own record and nothing else: no config row and no queue row
  is rewritten. A transfer rescheduled by an alert that has since
  expired keeps its later time.
- It acts on releases from the next block on (4.1). It cancels nothing.
- **An alert can hold a pending config change**, under the conditions of 3.6: it is active, of a watchtower
  the stored config names, and was raised before the change's own due time. It holds the change until it
  expires, where a transfer waits from its own request: a change has no row to reschedule. An alert raised
  at or after the change's own due time cannot hold it.

### 6.4 Fees and tips

- Every action pays its fee from the sender's balance, in the block that includes it. A transfer that waits
  pays everything then, the weight of its release included (4.2); only its amounts move at the release.
- **`MAX_CONFIG_CHANGE_TIP` and `MAX_ALERT_TIP` cap the priority fee per unit of gas.** A config change or an
  alert whose priority fee is above its cap is invalid. It is not lowered to the cap: what a transaction
  signs is what it pays.
- The tip goes to the producer, as any tip.
- **What a stolen owner key can burn, on an account with a guardian.** `owner` changes, one per
  `MIN_TRANSFER_DELAY` by the spacing (3.4), each costing at most its gas at the base price plus the cap,
  until the owner and the guardian sign a `both` change. Each also cancels the account's queued transfers
  (3.5), whose fees were paid at their requests and are not returned. On an account with no guardian the
  one key signs everything, and nothing bounds what its thief takes.
- **Recovery is for a lost owner key, not a stolen one.** Whoever holds the owner's key can keep an `owner`
  change pending, replacing it once each spacing, and a pending `owner` change refuses the weaker
  `guardian` change (3.4). Against a stolen key the remedy is a `both` change, which the owner, who still
  has the key, signs with the guardian. A key that is both lost and stolen is not recovered (question 15,
  every key stolen).

---

## Part 7. What is open

Each question has the rule the text above follows meanwhile. The numbers are those of the review rounds, so
they have gaps: the questions decided since are rules above.

| # | Question | Recommendation, followed above | Where |
|---|---|---|---|
| 8 | Is there a "maintenance" change that cancels nothing? | Defer: it is a second kind of change, with its own risks. Not designed here | |
| 12 | Delays of an account with no guardian | No lower bound | 6.1 |
| 15 | The values of the two tip caps; the default delays a wallet offers; who maintains the watchtower whitelist; several owner keys in one transaction; every key stolen | Open for discussion | Part 1, 6.3, 6.4 |
| 34 | Is there a cap on the whole queue? | None: gas and `max(MAX_TRANSFER_DELAY, the longest alert step)` bound the rows that are not due, and the rows that are due come on top until the release budget reaches them (2.5). One can be added later as one more check at a request | 2.5 |

**Where the rules depart from the proposal, on purpose.**

- A `guardian` change cancels and blocks transfers like the other two (3.5). The cost: whoever holds the
  guardian's key alone can stop an account's transfers while it keeps a recovery pending. The owner ends
  that with an `owner` change, and transfers stay blocked until that change is due.
- An alert or a config change acts on releases from the next block on, not at once (4.1): the release phase
  depends on nothing a producer chooses but the timestamp.
- An alert only rises and expires; nothing lowers one (6.3).
- A replacement of a pending change starts its own delay (3.4).
- The spacing between two changes of one signer set (3.4), and the caps on tips (6.4).
