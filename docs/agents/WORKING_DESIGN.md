# Starknet L1 — P2P design (the agents' working document)

**A working document of the coding agents, not a specification.** They keep it in step with
the code: it records the protocol as the code implements it today. It is
not an official Starknet document, nothing in it is final, and it changes without notice.

Principle: standard plumbing (discovery, transport) is reused from established chains; our effort
goes into the protocol's new parts (transaction relay, transaction pool, block relay, state validation, PoW).

**Basis.** The decisions this document builds on. Later items are numbered on from them.

1. No batches. A block holds a list of transactions; the header commits to it with a simple Merkle tree (hash
   function to be decided).
2. Each transaction comes with its sender's signature, which every node verifies itself.
3. Every transaction in a block is valid: the correct nonce and a sufficient balance. An invalid transaction is not
   included; a block holding one is invalid.
4. The block executor is part of the node and holds the state in a cache. The state is also kept in storage: a
   restart loads it, it does not rebuild it. An account's record is a balance, a nonce, an alert level and the
   time that alert was raised, with no definition (item 29).
5. No state root anywhere in the protocol.
6. A block is reverted from its undo record (item 15).
7. The state (as item 29 has it) is validated only for blocks of the most-work chain. A fork is validated when
   the node moves to it.

To keep it simple:

8. An account has a single live transaction: the one with its next nonce. A transaction with a later nonce is
   refused; the wallet sends it once the previous one is included.
9. One transaction per account is a rule of the pool only, not of block validity (item 13).
10. An incoming transaction is validated against the state. A verified transaction that is not valid on the state now,
    but may be in another block or on another branch, is kept in a cache and is never put in the block we build.
11. A transaction pays for its gas at two prices: the block's base price, which is burned, and its own
    priority fee, which goes to the block's producer (the fields: item 14).
    The block reward is constant.
12. The chain starts from a fixed genesis block and an empty state; the first rewards are its first balances (6.6).

Nonce, balance, fees, gas and authorization:

13. Nonce and balance each have two rules, one for the pool and one for a block. Pool: one
    transaction per account, the one with its next nonce, and a balance that covers the most the transaction can
    cost. Block: every nonce matches when the transactions run in order, and every balance covers the actual
    debit. One transaction per account is not a rule of block validity.
14. The fee fields are `price`, the most the transaction pays per unit of gas, and `priority`, the
    most of it that goes to the producer.
15. Gas is a function of the body and of the state the transaction executes against: a transfer that creates a
    record costs more than one that updates it. A block is undone from an undo record the node keeps
    for it: the records the block overwrote and the addresses of the records it created (the layout
    of the record is item 27's). The amount of a transfer is positive (4.1). Every amount is a
    128-bit whole number of base units, and one STRK is 10^18 base units
    (`ledger_core::UNIT_DECIMALS`): the decimals of STRK on Starknet, so that one STRK is the same
    number of base units on both layers. This document had not stated the decimals before; if the
    implementation design says otherwise, it wins. No rule of the ledger reads them: only what says
    an amount in another unit does (6.8).
16. Gas charges for verifying the authorization: one signature verification under the default definition.
17. Signature verification uses the supplied keys and transaction hash. A reorg cannot change
    that result. Execution separately checks the keys against the sender's and any required
    guardian's definitions in force at that point in the block (4.1).
18. For ordinary peer offers the node checks state and replacement rules before verifying
    signatures. A copy listed by a pending block can skip those admission checks (4.4).
    Banning a peer for an invalid signature is node policy (4.8).

For the base-price update in integers:

19. **The base-price update.** A block's base price follows its parent's gas `g` and its parent's base
    price: `base_price = max(base_price_min, base_price_parent · (1 + δ))`, where `base_price_min` is the
    network's least base price, a positive parameter, and
    `δ = c↑ · (g − gas_target) / (block_gas_limit − gas_target)` when `g ≥ gas_target` and
    `δ = −c↓ · (gas_target − g) / gas_target` below it. `c↑ ≥ c↓` are the largest steps per block, each a
    share of the price: a full block raises the price by `c↑` and an empty one lowers it by `c↓`. A network
    sets a step as a whole number of thousandths, `step` below, so `c = step / 1000` and a quarter is 250.
    Only the down-step is held to the whole price (`c↓ ≤ 1`); an up-step may be more, and one of 2,000
    thousandths triples the price on a full block.
    Gas above the limit counts as the limit. A result above `u128::MAX` is `u128::MAX`. At the two ends of the
    target one branch never applies: where `gas_target` equals `block_gas_limit` no gas is above the target and
    the price never rises, and where `gas_target` is zero no gas is below it and the price never falls.
    A base price is a whole number of the smallest unit, and the formula is over the reals. The
    change is rounded down, and is at least one unit whenever the parent's gas is off the target and the step on
    that side is not zero. Without that unit a price below `1000 / step` would never move: at a price of 1 with
    an up-step of a quarter, full blocks would leave it at 1 forever. So at such prices one block moves the price
    by more than the step. The rule refuses some parameters: a target above the
    limit, a down-step above the whole price, an up-step below the down-step (`c↑ ≥ c↓`), and a minimum of
    zero. No step or gas is too large for it: a base price is a `u128`, the type of a transaction's `price`,
    and the update is computed in 256 bits, which hold the largest price times the largest `step` times the
    largest gas.

For authorization proofs (section 8):

20. **Authorization proofs.** A proof attests which keys
    signed each transaction of a list. It carries no state root and proves no execution: the Nonce, Balance and
    Gas rules are still checked by executing the blocks. Its output is a
    digest of entries, one per signature, which are never sent: a node derives them from the blocks and its own
    state (8.1, 8.3).
21. Item 2 stands in the code: a node verifies the signature of every transaction it accepts (4.4). In the
    design of section 8 (8.5), a node that syncs checks the Authorization rule of the blocks of a
    checkpoint interval by a proof for the transactions the proof covers, in place of their signatures, and by
    the signatures of the rest, which it fetches whole (8.2, 8.3, 8.5). Block validity does not change: a
    block is valid by the rules of 4.1 alone, and a proof is only another way for a node to check the
    Authorization rule of blocks on its chain. A block commits to `tx_hash`s, not to authorization bytes
    (2.0), so the rule asks that a valid authorization exist; a proof shows that one does.
22. **Proving is not a protocol role.** Anyone may prove; nodes trust no prover. In the design of
    section 8 every node has a verifier (8.8), and keeps and serves the checkpoints (8.4, 8.7). Of that, a node
    with a verifier asks its peers for proven ranges over the blocks it holds, verifies, stores and serves them
    (8.5), and one that is behind, with its proven chain ending at its tip, syncs a checkpoint interval from
    them; one whose proven chain ends below its tip syncs by signatures (8.11).

To mine with Bitcoin's hash rate:

23. Proof of work is merge-mined with Bitcoin. A block is mined by a Bitcoin-format block header carrying
    SHA-256d work, whose coinbase transaction commits, in the standard merged-mining (AuxPoW) slot of the chain's
    ID, to the block hash (6.1), as merge-mined chains since Namecoin do. So the header has no nonce, and the
    proof of work is not the hash `H`. The block hash does not cover the
    AuxPoW: a block is the same block under any AuxPoW, and an AuxPoW that fails is held against the peer that sent it,
    never against the block. An AuxPoW names nobody: whoever does the work is paid only by being the producer, whose
    reward address the header carries (6.4). So the hash a pool is given to mine on is the block hash itself.
24. A producer does no proof of work: a **miner** does it for its blocks. A miner is no node. By the two
    calls of 6.8 it asks a producer for a **block candidate** that pays the address it names, searches for a
    proof of work for the candidate's block hash, and hands the proof in; the producer has a block once a
    proof passes (6.5). A candidate carries no work and is never relayed. The protocol pays a miner nothing
    apart from that: the reward goes to the address the candidate's header names, which is the one the miner
    gave.

For the memory a node holds for pending blocks:

25. A pending block is forgotten a few block intervals after it was first received (4.5 step 8). It can go
    sooner: the transactions held for pending blocks alone are kept in memory, under a cap
    (`max_held_bytes`), and past it pending blocks are forgotten, the deepest first, then the oldest (4.5 step 8,
    4.9), a header sync's too (3.5 step 4). Without the cap a peer could make the node hold the pending caps'
    worth of full blocks in memory.

For bodies without authorizations (section 8.7):

26. **Bodies without authorizations.** A `txs` row may hold a transaction's body alone, with no
    authorization, and any node serves the body of every transaction it holds, with `GetBodies` (8.7). A node
    that syncs an interval from proofs asks for the bodies of the covered transactions it holds in no form, and
    writes such a row for each one it holds no copy of signed by the keys its block's list names (8.5),
    with those keys.

For the undo record (sections 4.2 and 5.1):

27. **The undo record is a list of state rows.** The undo record of a block is the earlier value of every state row the block
    wrote: one entry per row, however many times the block wrote it, in key order, where a row that did not exist
    before the block is marked absent. Reverting writes each earlier value back, which deletes the rows that were
    absent. The layout takes rows of any state table without a change to `revert`. The tables are two groups: the **execution state**, which is
    what the rules read when a block is applied (`accounts`, the queue of delayed transfers and the other tables of item 29, and `account_configs` of
    item 31), and **node storage**, which is every other
    table. The undo record is node storage: no rule reads it, and the executor, which reads the execution state
    alone, is handed it by the node.

For the account design (`docs/agents/ACCOUNT_TX_DESIGN.md`; the types are `ledger_core::transaction_kinds`
and `ledger_core::account_definition`; a node carries and applies these transactions and no other, as
item 34 says, with what of it is provisional):

28. **Accounts with configs, delayed transfers and alerts.** A transaction is one of the account
    design's. An account has a config (the hashes of its keys, item 31; a threshold; three delays;
    watchtowers; at most one guardian). An account with no config row has its **initial config**: the
    one key whose hash is its address, at threshold 1, with no delay, no watchtower and no guardian
    (`AccountDefinition::initial`). An address is then the hash of one public key
    (`PublicKey::address`). Only a config change can replace the initial policy. The code calls a
    config an account definition (`AccountDefinition`) and a guardian's signers the custodian's. A
    transaction is an **action**: transfers, a partial change of the config, or an alert that raises the
    sender's own alert. Its body may end with 32 bytes of metadata, which no rule reads (item 36). Item 30
    has the rules. An action is the one kind of transaction, and its encoding says so nowhere: a
    transaction is its body, which starts with the version, then its authorization, and a body is hashed
    whole, so a transaction's hash covers its body's bytes. The kind byte 0 that came first while
    there were other kinds (a cancel and an execute) is gone; no version changed for it, of the body, the
    peer protocol or the storage format: a devnet takes the change by starting over. Unlike item 8, an account may have several transfers waiting.
    An action is authorized by the account's keys at its threshold and, when its body names the signer
    set `both`, by its guardian's keys at the guardian's threshold; a recovery, whose body names
    `guardian`, by the guardian's keys alone (the signed body names the set, so the guardian's signature
    can be neither stripped nor added). The node accepts one signature per signing role.
    Its account definition holds up to eight key hashes. It uses up to three
    alert levels with automatic expiry.

    Separately, the ledger library's `AccountPolicy` allows up to twelve
    logical keys and checks thresholds against the actual key count.
    Its [persistent watcher alerts](ACCOUNT_TX_DESIGN.md#persistent-watcher-alerts)
    use duration tags 3–9, with 0 to clear. Lowering or clearing requires
    an explicit transition at or after the current level's deadline, in
    exact block seconds.

    The ledger also defines the [triplet encoding](ACCOUNT_TX_DESIGN.md#triplet-encoding)
    for separate transfer and configuration rules. A row holds a
    guardian flag, owner count and delay tag in three bytes. A one-byte index
    can select one of six rows.
    [Complete account policies](ACCOUNT_TX_DESIGN.md#complete-account-policy)
    encode each list count in one byte. `BoundedVec` takes a `u16` cap. Caps up
    to 255 use one count byte. Larger caps use two little-endian bytes, even
    for an empty list. Validate the proposed fields
    together, then check the guardian address against the sender and every
    key against the network's enabled schemes. The ledger verifies
    [both signature lists](ACCOUNT_TX_DESIGN.md#signatures-under-an-account-policy)
    over one hash and checks the supplied public keys against the two
    accounts independently.

    The library's [policy transaction format](ACCOUNT_TX_DESIGN.md#policy-transaction-encoding)
    signs the selected triplet index on transfers and configuration changes.
    Alerts carry just the level. Under the policy domain `SNPQ/TX/POLICY/v0`,
    the signing hash covers the network ID followed by the body, which
    starts with the transaction version.

    The library's [pending policy rule](ACCOUNT_TX_DESIGN.md#replacing-a-pending-policy)
    compares base delays and enforces five minutes between equal-delay
    requests. Current transactions still follow the signer rules in item 30.

For the state of the account design (sections 4.2 and 5.1; the node storage layout design):

29. **The state holds an alert, a config row and the queue of delayed transfers.** The account record is a
    balance, a nonce, the level of the account's last alert and the time that alert was first raised
    (item 30); an account that never raised one has no alert and the time 0. The
    config is not part of the record: it is in a table of its own (item 31). Two state tables hold the
    transfers that wait: `delayed_transfers`, the **queue**, has one row per transfer under the key
    `(release time, sequence number)`, and `delayed_meta` has the next sequence number. A row holds the hash
    of the transaction that requested the transfer, its sender, the timestamp of the request, the sender's
    cancel count at the request, the number of recipient records the request paid to create, and the
    transfers. The release time in a key is the time the row is next examined, not a promise: the release
    phase (item 30) computes the release point again when it examines the row. Nothing is reserved: the
    amounts stay in the sender's balance until a block releases the row.

For the rules of the account design, which the state of item 29 is laid out for
(`docs/agents/ACCOUNT_TX_DESIGN.md` has the reasons and the cases; the node storage layout design). The
executor holds them (`starknet-pq-p2p::tx_execution` and `release_phase`), and the node applies every block
through them (`Executor::apply_kinds`, item 34):

30. **Who signs, what waits, and what a block does with the queue.**
    - **Signer sets.** An action's body names its signer set (`ACCOUNT_TX_DESIGN.md`, part 1): `owner`, the
      account's keys alone, `both`, those and the guardian's, or `guardian`, the guardian's alone. The set
      is part of the hash every signer signs. An action's authorization names a set too, and carries
      exactly its signatures: the owner's, the owner's and then the guardian's, or the guardian's; an
      action whose authorization names another set than its body does not decode. On an account with a
      guardian a transfer is signed by `both`, a config change by `owner`, by `both` or, as a **recovery**
      (`ACCOUNT_TX_DESIGN.md`, 6.2), by `guardian`, and an alert by `owner`; on an account with no
      guardian everything is signed by `owner`. Any other set is invalid. A recovery can set only
      the owner's key hashes and the threshold, either, both or
      neither. It is refused on an account whose config in force has a recovery delay of "never"
      (`RecoveryOff`), and is otherwise the config change it is, due after the recovery delay, with the
      replacement and spacing of `ACCOUNT_TX_DESIGN.md` 3.4: the weakest set, a recovery replaces none of
      the owner's or of both, either of which replaces it, and replaces the guardian's own once the
      spacing has passed. The signed body starts with version 1, ends with its optional metadata (item
      36) and hashes under `SNPQ/TX/ACTION/v0`.
    - **Deadlines use exact block seconds.** A request at `t` with delay `d` is due at
      `t + d` (`ledger_core::due`). The first eligible block has a timestamp at or after
      that second. A zero delay takes effect in the request block.
    - **A transfer waits** the longer of its account's transfer delay and the longest step among the
      alerts active at its block of the watchtowers its account names, never their sum
      (`ledger_core::action_wait`). With a wait of zero it pays in its block, so its balance must
      cover its fee and its amounts. With a longer one it becomes a row of the queue under
      `due(now, wait)`: its balance must cover its fee alone, whatever its amounts, the fee is taken,
      and nothing is reserved; the release holds the amounts against the balance. A transfer is
      invalid while its account has a pending config change that is not due. No release point of a row of the queue overflows: a
      block's timestamp is at most `MAX_BLOCK_TIMESTAMP` (6.3).
    - **A config change** goes to the one slot of its account's config row and waits there: the transfer
      delay when `both` signed it, the owner delay when `owner` did, and the recovery delay when the
      `guardian` did. There is no special case for a delay of zero or for a change that changes nothing.
      It is checked at its request: applied to the config in force it must give a config (a list in order
      with no entry twice, a threshold within the number of key hashes, delays in order) that the network
      allows: delays within the bounds, every watchtower on the whitelist, and its own account neither
      its guardian nor one of its watchtowers. While a change is pending and not due, a new one of a
      weaker signer set is invalid, one of a stronger set replaces it at once, and one of the same set
      replaces it only from the end of the **spacing**, `due(requested at, MIN_TRANSFER_DELAY)` of the
      pending one. A request writes the row: the stored config becomes the config in force (which folds
      in a change that was due), the cancel count rises by one, and the slot holds the new change with
      its signer set and the block's timestamp. Raising the count **cancels every delayed transfer of the
      account**: a row of the queue carries the count it was requested under and is dead once the two
      differ. Its due time and its spacing end fit a `u64` by the bound on a block's timestamp (6.3). The
      body's `priority` is at most `MAX_CONFIG_CHANGE_TIP`.
    - **Alerts.** An alert is an action of a watchtower on its own account: its sender is on the
      network's whitelist, and its level names a step of the network's table of alert steps
      (`ledger_core::alert_delays`: at most three steps, each at least a second and longer than the one
      below; three is what the alert level's encoding, levels 1 to 3, can name). It writes the level and the time it was raised to the sender's record. It is active from
      its block and expires at `due(raised at, step)`: active in a block stamped before that time and in
      none after (`ledger_core::active_alert`). An alert only rises: while the sender's alert is active
      a new one must name a longer step, and it keeps the time the alert was first raised. Nothing
      lowers an alert. The body's `priority` is at most `MAX_ALERT_TIP`. An account's config names
      watchtowers; an active alert of one of them lengthens the wait of the account's transfers, at the
      request and at each examination of a row, and holds a pending change it was raised before the due
      time of (item 31).
    - **The release phase.** A block starts, before its first transaction, by examining the queue
      (`starknet-pq-p2p::release_phase`). The phase is a function of the state the parent left and the
      block's timestamp; nothing in the block's body is for it. With a budget of
      `block_release_gas_limit` it reads the head of the queue until there is none, the head's release
      time is above the timestamp, or the head's weight is above what is left of the budget: it stops at
      the first row that does not fit and looks for no lighter one behind it. Every row it examines
      counts its whole weight and gets one outcome: **dropped as canceled** when its cancel count is not
      its sender's; **rescheduled** when its release point, `due(requested at, wait)` with the wait
      under the sender's config in force and the alerts active at this block, is above the timestamp
      (the row is written again under that point); **dropped for insufficient funds** when the sender's
      balance is below the sum of its amounts, and then nothing is paid, not a part; **released**
      otherwise: the sender is debited and each recipient credited. The phase charges nothing. The
      header's `release_commitment` is the Merkle root of final outcomes in order (6.1), and a block whose
      field is not what the node's own phase gives is invalid. A state that breaks its own rules under
      the phase (a row whose sender has no config row, amounts that do not fit), or a
      credit that overflows a recipient's balance, makes the block invalid with a typed failure; no
      substitute is used.
    - **Gas.** A block's header commits to the sum of its transactions' gas, so each case has one formula,
      computed from the body and from the state at the transaction's point in the block, never from the
      signatures that were relayed. Every action pays for `S` signature verifications, the bytes of
      its encoded body and one balance change, that of its sender. `S` is the number of
      signatures the state asks for: the account's threshold, plus the guardian's own threshold
      when the signer set is `both`, both under the configs in force; for a recovery, the guardian's
      threshold alone. To that:
      - a transfer that pays in its block adds a balance change per transfer and a record creation per
        record it creates;
      - a transfer that waits adds the **weight** of its row: a delayed row, a balance change per
        transfer and a record creation per recipient that has no record at the request. The same weight
        is what the row counts against the release limit of the block that examines it, so the request
        pays for its release, whatever becomes of the row;
      - a config change adds the encoded bytes of the config it gives, at the cost of a definition byte;
      - an alert adds nothing.

      The formulas and every value are placeholders (`ledger_core::gas`: `action_gas`, the weight
      `delayed_transfer_weight`, and `KIND_GAS_MAX`, the most an action can have, which every network's
      `block_gas_limit` is at least, item 33). Gas charges the signatures the state asks for at one
      cost each, whatever their scheme, which is exact only while the schemes a network accepts cost the
      same to verify and an authorization carries no more signatures than the threshold; both are open.

      A pending transaction's gas, and whether it is valid at all, can
      change along one chain without a transaction of its account, which the bound checked at admission
      rests on (see *Pool rules and block rules*): a watchtower's alert turns a transfer that pays now
      into one that waits, an alert's expiry turns it back, and a pending change becomes due with the
      passing of time alone and can change the threshold. The guardian's own config changes `S` of what
      it co-signs.

    Before reading state or verifying signatures, `ActionBody::check` checks three rules.
    A body signed by the guardian alone must be a recovery and may change only the owner's
    key hashes and threshold (item 30). An alert cannot be co-signed. Every transfer moves
    a positive amount (section 4.1). These rules also apply to bodies received through fast sync.

    The fee and the Balance rule are `ledger_core::fee`'s: what a transaction pays in a block and the
    most it can pay in any, from its two prices, and the balance it leaves its sender.

    The values of these rules that are the network's to set, the same on every node
    (`ledger_core::DelayParams`, in the node's configuration as `delay_params`): the bounds on the delays
    an account may set (`ledger_core::DelayBounds`): the shortest and the longest transfer delay, the
    longest owner delay and the longest recovery delay, checked together as `1 ≤
    shortest transfer ≤ longest transfer ≤ longest owner ≤ longest recovery ≤ 365 days`; the table of
    alert steps, whose longest is at most 365 days and may exceed the longest transfer delay, since it
    caps how long an alert holds a transfer and not what an owner sets; the whitelist of watchtowers, at
    most 64 addresses; the two tip caps; and `block_release_gas_limit`, at least the weight of the
    heaviest delayed transfer, so that no row stays first in the queue for good.
    A config's type keeps every other bound, the order of the three delays and the 365 days included,
    and a config is held to the network's bounds where it enters the state,
    in the result of a config change: its transfer delay is at most the longest, and with a guardian
    at least the shortest (an account with no guardian may set any, none included); its owner delay is at
    most the longest; and its recovery delay is "never" or at most the longest. The first bound broken,
    in that order, is the refusal's reason. A devnet has a shortest transfer delay of 3 minutes, a
    longest of 2 days and alert steps of 5, 10 and 20 minutes, where production has
    30 minutes, 2 days and 6 hours, 1 day and 7 days; 365 days for the owner delay and the
    recovery delay, up to three funded accounts as watchtowers (`docs/DEVNET.md`), tip caps of 1,000
    base units per unit of gas, and a release limit equal to the block gas limit; the last three are
    placeholders. Its shortest delay is above `F` (section 6.3), so a producer cannot skip one by
    stamping its block ahead. A node's rules read the parameters (item 34), and a devnet's data
    directory is bound to them (`network_params`): a run with others is refused on it.

    The executor's entry points are `Executor::apply_kinds` for a block, `Executor::check_kind_at_tip` for
    admission, which holds a transaction to the most it can pay, `Executor::block_fields` for the gas and
    the release commitment a header of a block must carry, and `Executor::releases`. A block is the
    release phase, then its transactions in order, then the producer's income. Each
    transaction is checked in one order, and the first check it fails makes the block invalid and leaves the
    state as it was:
    1. on the body alone: that it is an action, the node's network, the rules of `ActionBody::check`, and that a
       transfer names a recipient;
    2. the nonce;
    3. the sender's config in force at the block's timestamp, or its initial config (item 28)
       when it has no row. The guardian's config is read the same
       way, so a guardian with no row signs with the key its address is the hash of;
    4. the signers, one key per signer of the body's signer set, as a transaction carries one signature
       per signer: the keys are those of that set and of no other; the set is one the action may have on
       this account, and for `guardian` its config in force has a recovery delay that is not "never"; the
       owner's key is a key of the config in force, whose threshold one signature meets; for `both` and
       `guardian`, the guardian's key likewise under the guardian's own config in force (its
       initial config when it has no row). A config with a threshold above one has no transaction that meets it;
    5. what the kind asks, as above;
    6. the price, at least the block's base price, and what the gas costs at it;
    7. the balance.

    Who signed is an input of the executor: the hashes of the keys the block's transaction list names
    for the transaction (item 35), whatever copy the node holds. Execution compares them with the
    configs in force at the transaction's point in the block. A copy the node holds is the block's only
    when signed by those keys, and a covered record must name the same keys (8.4, 8.5).

For the config in the state (sections 4.2 and 5.1; the node storage layout design):

31. **A config holds key hashes, and the state keeps it in a row of its own, with one pending change.** A
    config holds each key as its **key
    hash** in a config change
    and in the state. A key hash is the hash an address is under the default definition,
    `H(address tag, scheme, public key)`, so the address of a default account is the hash of its one key. It
    is 32 bytes whatever the scheme's key size, which is 32 bytes for the SLH schemes and over a thousand
    for a lattice scheme, so a config is 27 bytes, 8 more when it has a recovery delay, and 32 for each key hash,
    watchtower and guardian: 579 at most.
    It holds three delays, in seconds of block time: the **transfer delay**, the **owner delay**, which is
    at least the transfer delay and at most 365 days, and the **recovery delay**, which is "never" or at
    least the owner delay and at most 365 days, and is "never" for an account with no guardian. The
    transfer delay is how long a transfer waits and how long a config change signed by both waits; the
    owner delay is how long a change signed by the owner alone waits; the recovery delay is for a change
    signed by the guardian alone, a recovery (item 30). The bounds a network sets on the
    three delays (`ledger_core::DelayBounds`, item 30) are enforced where a config enters the state.
    The keys themselves are carried by the authorizations they sign: an authorization is valid under a
    config when its key hashes to one of the config's key hashes and its signature verifies under
    the key. The state table `account_configs` has one row per account that requested a config change. The row
    holds the **stored config**, as stored after folding due changes, then a **cancel count** and one slot for a
    **pending config change**: the change as its transaction carries it, the signer set that signed it and
    the timestamp of its request. The stored config is under the bounds of item 28 (1 to 8 key hashes, a
    threshold of 1 to their number, the three delays in order and at most 365 days, at most 8 watchtowers, each
    list sorted with no entry twice); a row that breaks one does not decode. The network's bounds on the
    delays are its parameters (item 30) and are not bounds of the row. The table is apart from
    `accounts` because a transaction reads its sender's config and no recipient's. Only a config
    change writes this row.

    No rule reads the stored config. Every rule reads the **config in force** at the block's timestamp
    (`AccountConfig::in_force`), a function of the row, the records of the watchtowers the stored config
    names, and the timestamp: the stored config when the slot is empty or its change is not due, and the
    stored config with the change applied when the change is due. A change is due at a timestamp that
    has reached its own due time, `due(requested at, delay)` with the delay
    its signer set has in the stored config, unless an alert holds it: an alert of a watchtower the stored
    config names that is active at the timestamp and was raised in a block stamped before the change's
    own due time. An alert raised at or after that time holds nothing, so the watchtower records are read
    only from the own due time to less than the longest alert step after it. Nothing is
    written when a change becomes due: the row changes only when the account's next change request
    folds the due change into the stored config. A change that is due counts as an empty slot. A row
    whose pending change gives no config in force (it does not apply, a
    watchtower's record holds an alert no action writes) is the state breaking its own rule, reported
    with a typed error (`ConfigRowError`). An account that has never requested a config change has no row, and its
    initial config (item 28) in force. A delayed transfer's sender always has a row, since the initial
    config has no wait.

Two more rules, numbered after the account design's: one of consensus and one of the encoding.

32. **Timestamp rules** (6.3). The difficulty adjustment reads header timestamps, so they
    need rules. A header's timestamp is greater than its parent's, where Bitcoin
    asks for more than the median of the previous 11, and at most `MAX_BLOCK_TIMESTAMP`, so that no time a
    rule computes from it overflows; and a node does not accept a block stamped more than `F`
    ahead of its clock, 60 seconds as a placeholder where Bitcoin has two hours.
33. **Bounds on a transaction** (item 30 has an action's gas).
    Besides the Gas rule of block validity, the encoding bounds a transaction's
    size. An action body holds up to 16 transfers, a config change or an alert, and its optional
    metadata (item 36). A one-byte transfer count precedes up to 16 entries of 48 bytes each.
    The delayed row uses the same count. General lists and byte strings
    retain four-byte lengths. This changes transaction hashes and stored rows,
    so existing devnets start over with the same version numbers.
    The body is at most 885 bytes. An authorization is the owner's, the guardian's or
    both (`MAX_ACCOUNT_AUTHORIZATION_BYTES`), each one key and one signature of a scheme the code supports, whose
    lengths the scheme fixes. `MAX_AUTHORIZATION_BYTES`, and through it `MAX_TRANSACTION_BYTES` and the
    Txs-reply bound, is the longest over all the schemes the code supports, not the configured one (about 17 KB
    for one signature, set by the 128f schemes). Anything longer does not decode and can be in no block. And a transaction's
    gas is at most `KIND_GAS_MAX` in every state, since every field it charges is capped; a network's
    `block_gas_limit` is at least that (a node refuses to start on a lower one, `ConfigError::BlockGasLimit`), so
    every transaction fits a block of its own and no rule bounds one transaction's gas (4.1, Gas rule). The values
    are placeholders. The encoding's bounds give every length read from a peer a cap before anything is allocated
    for it.

For the node on these transactions (design part 4.5 of the transactions design, of which this is the first
step):

34. **A node carries, stores and applies the transactions of the account design, and no other.** Every
    message that carries a transaction or a body, every stored transaction and body, the pool, the
    templates, the API and the wallet are on `ledger_core::transaction_kinds::Transaction`, the only
    transaction the code has. What the node does with them:
    - **Arrival.** A transaction's signatures are verified once, without the state
      (`Transaction::verify_signatures`); a failure is an invalid signature of the peer. The body-alone
      rules of item 30 run there too.
    - **Admission.** The pool then runs the executor's check at the tip
      (`Executor::check_action_at_tip`), with the hashes of the keys that signed, on the tip's state
      and at the tip's own timestamp: no release phase runs and no clock is read, so every node on a
      tip judges a transaction alike. It misjudges a transaction whose standing the next block's
      timestamp or release phase changes, both ways: one they make invalid (signed under a config a
      change replaces when it comes due) is admitted, fails in the template and is dropped there; one
      they make valid (a transfer a release pays for, one a change that comes due unblocks) is
      refused, and its wallet offers it again a block later. A transaction that fails a rule there
      (a key that is not the account's, a signer set the action may not have) is refused with the rule
      (`Refusal::RuleNotMet`) and without a penalty for the peer, since the state it was checked
      against is the node's own.
      A tip change that touches a pooled transaction's sender places it again, and a refusal then
      drops it; after a block is undone, every sender of the pool and of `waiting` is placed
      again. The pool holds one transaction per account, of any action. One with the pool's
      nonce takes its place when its signer set is stronger (guardian, then owner, then both),
      whatever the prices, and when the set is the same and its price and its priority are both
      higher by the margin. A weaker set never takes the place, even with the margin. This departs
      from the transactions design, which lets the margin decide whenever the set is not stronger:
      the stronger set could then take the place back for nothing, and the two would replace each
      other without end, each replacement relayed. The refusal is `Refusal::MarginNotMet` in both
      cases.
    - **Templates.** `Executor::block_fields` runs the release phase and then the selected
      transactions once, at the template's timestamp, and gives the template's gas, its release
      commitment, the transactions it leaves out and which of those failed; the list root is that
      of the transactions the template holds. The result is kept, without any state, and used
      again while the tip, the ordered selection and the exact timestamp stay the same.
      Changing the timestamp by one second can change which releases are due and which
      transactions are valid. A stop of production retains the last result.
      A selected transaction that fails there is
      left out and dropped from the pool, as an evicted one is (`NodeMetrics::txs_dropped_in_template`),
      which is how a transaction that stopped being valid leaves a producer's pool when no tip change
      touched its sender; on a node that builds no template it stays until its nonce passes or its
      TTL does. Its sender's place in the pool is then free, and a transaction of that sender in
      `waiting` (one the dropped one replaced) is placed again at once. A block candidate the
      producer made earlier on the same tip (6.8) may list the dropped transaction and still be a
      valid block, stamped before what made it fail: its body is kept while a remembered
      candidate lists it, so that a proof for that candidate can store the block. The cap on
      remembered candidates (6.8) bounds the bodies kept. The first transaction whose gas would take the template's above the block's limit is
      left out with every one after it, and one whose priority fee would overflow the sum of the
      block's is left out too: they did not fail, and stay in the pool. A release phase that fails
      gives no template.
    - **Blocks.** A block is applied by `Executor::apply_kinds`, under the keys the block's transaction
      list names for each transaction (4.4 step 3), whatever copy the node holds: one signed by other
      keys, and a row that holds a body alone (8.7), alike. The keys of the copy the node holds, and the
      keys a body-alone row stores (table `proven_signers`, written with the body in one transaction),
      decide which copy a block's is, not the keys it runs under.
    - **Authorization records.** A record's bits are read under the configs in force at the
      transaction's point in its block (8.3): the account's for the owner's bits, its guardian's for the
      custody bits. Only execution has that state, so execution turns the key hashes it runs under into
      bits, and returns both for each transaction (`ResolvedSigners`). Executing a block under the
      hashes of the keys its list names gives their bits, and a covered record of the block must have
      those bits (`check_record`): the proof covers the keys the list names. A node keeps
      the bits of every transaction of each block of its current chain (table `block_signer_keys`,
      written and deleted with the block's undo record). A prover makes a block's
      records from them; extending the proven chain over held blocks checks a listed covered record
      against them (`check_record`). A prover covers any transaction whose signatures are all of the
      proven scheme, a later one and one the guardian co-signs included: the owner's entries first, then
      the guardian's.
    - **Devnet.** Genesis funds each account at the hash of its original public key.
      Odd accounts install their policy at nonce zero with
      an owner-signed change under the initial config, whose owner delay is zero.
      An account of even index has no delay and no guardian, and
      pays in its block. One of odd index has account 0 as its guardian and transfers that wait the
      network's shortest transfer delay, or ten block intervals within its transfer delays at index 3 modulo 4: the transaction simulator signs its payments with `both`, its own key and
      account 0's, even while account 0 has nonce zero, and follows each to its release or
      drop by the node's status index (`Node::delayed_status`). It follows each payment of an account with the long delay, ahead of
      the other accounts' turns, by a config change that changes nothing, signed by the owner alone, which
      cancels the payment; it sends nothing more from that account while the change holds it (the
      **Wallet** bullet). It then has the account overdraw: a payment, then, ahead of
      the turns, a transfer to the account itself of its balance but the most that transfer can cost in
      fees, which spends the payment's amount while that one waits. The release phase pays the payment and
      drops the overdraft for insufficient funds, unless the account received enough meanwhile to cover
      both. Account 5 alone has recovery on, after its owner delay, the shortest delay, and a recovery key anyone
      can derive (`RECOVERY_KEY_TAG`): the transaction simulator sends one recovery of it at nonce 1, the transaction
      after setup, signed by account 0's key alone, and pays from it with the recovery key
      once the recovery is in force. Every other account's recovery delay is "never".
    - **Wallet.** It reads each account's config in force at the node's tip with its record, in one
      turn of the node (`Node::account_config`). It signs an account's orders with the one of the
      account's keys that config lists, its original key while the node holds no config row; when
      that config lists neither key, or asks for more than one signature, it sends nothing from the
      account but a recovery. It sends nothing at all from an account while that config holds a
      pending change that is not due (`ConfigInForce::pending_change`), which is when the node refuses
      the account's transfers: whoever sent the change, and whatever holds it, its own due time or an
      alert. It keeps no deadline of its own: the hold ends when the node's config shows no pending
      change, and comes back when a reorg brings one back. It sends a recovery of an account it holds
      a recovery key of, which needs a guardian and a recovery delay: a config change the guardian
      signs alone that makes that key the account's one key, at a threshold of 1, paid for the
      guardian's signatures alone, which holds the account like any change. Once the recovery is in
      force it signs with the recovery key, and after a reorg that takes the recovery out, with the
      original key again. The guardian follows that config too: the one it names co-signs a transfer
      and signs a recovery, with the key its own config in force lists when it is one of the
      wallet's accounts, whose threshold the gas counts; a transfer under a config that names no
      guardian is signed by the owner alone, and the wallet sends nothing a guardian signs under a
      config naming one it holds no key of, and no recovery under a config with no guardian or a
      recovery delay of never. The devnet's transaction simulator sends one recovery, of one
      account (the **Devnet** bullet).
    - **Signature schemes.** `spq_getNetwork.schemes` lists enabled numeric wire
      IDs in strictly increasing order. Even a single scheme is a list. The
      network reports no preference or safety flags. Funded accounts cycle
      through the list, using their index within a scheme for key derivation.
    - **API.** `spq_getNetwork.tx_versions` lists the transaction versions the node accepts
      in strictly increasing order, currently `[1]`. Each decoded body in `spq_getBlock`
      reports its own numeric `version`, its `signer_set`, and its `action` with what that
      action carries: the transfers, the fields a config change sets, or an alert's level. The
      body's JSON is the one `ledger_core` writes for its own types (its `serde` feature,
      `Serialize` alone), so the API keeps no second type of a body to fall out of step with
      it; a transaction still enters a node as its canonical encoding, never as JSON.
      See `docs/DEVNET.md` for the RPC refusal codes. A broken state invariant or a stopped node
      gives JSON-RPC `-32603` (`Internal error`). Internal and transaction decoder
      diagnostics stay in the node logs. A malformed transaction parameter returns
      `-32602` and undecodable bytes return `MALFORMED_TRANSACTION` (1). All three
      omit `error.data`. Before any state check, a decoded transfer with no recipients
      gives `EMPTY_TRANSFER_LIST` (15) and a zero amount gives `ZERO_TRANSFER_AMOUNT` (16).
      Validation overflow gives `ARITHMETIC_OVERFLOW` (14). All omit `error.data`.
      `spq_getAccount` shows the account's config at the
      tip's timestamp, the time admission judges at: the stored config, the config in force, the cancel
      count, the pending change with its own due time, the end of an alert's hold on it and whether it is
      due, and whether transfers are blocked. Without a config row both definitions show the
      initial key, even for an unknown address. Reading creates no row. Section 4.4 of
      `ACCOUNT_TX_DESIGN.md` describes block, status and account reads.

35. **A block commits to the copy of each transaction it holds.** A transaction's hash covers its body
    alone, so it does not say which signed copy a block holds. Each entry of a block's transaction list is the
    hash with the ordered, scheme-tagged public keys of the sender and guardian (`tx_entry`, 2.0).
    The leaf of `tx_list_commitment` is the encoded entry (6.1). `BlockAnnounce`,
    `BlockTxHashes` and the table `block_txs` carry the entries,
    so a node that holds a body without its signatures can still recompute and serve a block's commitment.
    A producer lists each transaction with the keys of the copy it executed. The hash, the pool and every lookup
    by hash are unchanged. A copy is the block's only when it is signed by the keys its entry names: a node
    holds the copies pending blocks need by entry, asks for the block's copy though it holds another, and
    executes a block under the keys its list names, whatever the keys of its `txs` rows (4.4 step 3, 4.5
    step 5, E4). A request for a block's transactions names their entries (`GetListedTxs`), and a peer answers with the copy each entry names or not at all (2.3); a copy of other keys in
    the reply is refused before any state is read (4.4). Fast sync takes the keys from the list too (8.4,
    8.5): a covered record must name the keys its block's entry names, a record that names others is the
    listing's fault, and a node that holds a copy of other keys extends its proven chain all the same.
    `spq_getBlock` shows each transaction's key hashes beside its hash (`tx_key_hashes`), and a prover proves
    a block only from the copies its list names (8.9).
    *Open:* a `txs` row holds one copy of a transaction, so a block stored with a copy signed by other keys
    than its row's is stored without that copy (E3): the node cannot serve it, and a prover on it cannot prove
    past that block (8.9).

36. **A transaction may carry 32 bytes of metadata, which no rule reads.** The last field of an action's
    body, on every action, is always one byte, 0 for none or 1 followed by the 32 bytes; any other value
    fails to decode. It is signed, part of the transaction's hash, charged as bytes of the body and shown
    by `spq_getBlock`; no state holds it. No version changed for it, of the body, the peer protocol or
    the storage format: a devnet takes the field by starting over.
37. **A header states its height** (decided 2026-12-16). `height` is a field of the header, after
    `parent_hash`: 0 for the genesis block and the parent's plus one for every other, so the block hash
    covers it. Bitcoin's header has none and a node there counts it; Ethereum's has `number`. It is here so
    that a header given without its ancestors, as a light client or a reader of a chain proof is given one,
    says where it is in the chain, and so that a rule keyed on a height can be checked on one header. A
    header at another height is refused as one with a wrong base price is (4.5 step 3), and a node refuses
    to start with a genesis header that is not at height 0.

For the implementation: storage is behind a general `Storage` trait, with an in-memory implementation
and one on disk; the protocol has one hash function `H`, BLAKE2s-256 today, behind one name
(`ledger_core::LedgerHasher`, see "The hash function" below); transactions, signatures, account records
and gas are the ledger crate's (`ledger_core`), in its encoding; a network accepts a set of signature schemes, a
config value, and each key and signature names its scheme by a tag, so a later scheme is a new tag; every
constant is a field of a config struct, with provisional values.

**The hash function.** Every hash of the protocol is `H`: a transaction's hash, a key hash and an address, a
block's hash, the commitments to a block's transactions and releases, the digest of an authorization's bytes, and
the digest of an authorization list. Code reaches it only through `ledger_core::LedgerHasher`, and a lint refuses
BLAKE2s by name elsewhere (`disallowed-types` in `clippy.toml`), so replacing `H` is a new implementation behind
that name. Three hashes are not `H` and do not move with it: the internals of a signature scheme (SLH-BLAKE2s is
BLAKE2s by definition; a scheme is replaced by a new scheme tag), the SHA-256d of the Bitcoin-format proof of work,
and the proof system's own hash (the fold output of 8.1 and stwo's commitments), which a proof format fixes. The
leaf circuit rebuilds `H` for the key hash and the list digest (8.1), so a new `H` also needs a new circuit and
proof format. A replacement outputs 32 bytes. It changes every identifier, so it starts a new chain from a new
genesis; replacing `H` on a running chain is not designed.

What follows from these, and is assumed throughout: no aggregators on the network; no anchor, so a transaction expires
only when its nonce is used (a node still drops what it holds after a TTL); no Lag, Anchor or Uniqueness rules; no
skipped transactions and no record of charges; the base price is computed from the parent's gas, since every included
transaction executes.

**First version (demo):** the accounts a devnet funds and its transaction simulator pays from are single-key accounts, each at the hash of its original key (item 34); every other one has account 0 as its guardian and transfers that wait the network's shortest transfer delay, 3 minutes, or ten block intervals held within the transfer delays for every fourth, which the transaction simulator co-signs with account 0's key. A node applies every transaction kind of item 30; the transaction simulator's wallet and fabricated payments send transfers, config changes that change nothing to cancel the long-waiting ones, and overdrafts that a release phase drops for funds.

*Implementation status:* the crates (`starknet-pq-p2p`, `-net`, `-producer`, `-miner`, `-devnet`) implement this design, with
real signatures, on storage in memory or on disk (`starknet-pq-storage`: a redb database file; a production network
may want another engine, for example RocksDB). A wallet (`starknet-pq-wallet`) is a non-pool peer that runs its own
node for the state and announces its transaction again until a block includes it. A wallet that runs no node
asks one over a JSON-RPC API outside the peer protocol (`starknet-pq-api`, on `spq-devnet` with `--api-listen`):
an account's record at the tip, the tip, a block (decoded, and when asked the
canonical bytes of its header, of its transactions' bodies and of its AuxPoW beside, so a client can check
them against the block's hash and its transactions' hashes itself, each the hash of those bytes, and check the
block's proof of work),
transaction status and submission of canonical transaction bytes. Transfers, config changes and alerts
share the same submission method. The node checks signatures before the service loop processes the
submission. Reads take one turn of the loop. Clients poll for blocks.

The node still lacks a separate slot
class for wallet connections (1.2); TLS and session authentication, and discovery wiring (section 1), so a
node's peers are a configured list of addresses or names; a miner on real Bitcoin mining software: the miner
(`starknet-pq-miner`, item 24) works on a simulated Bitcoin mining job that commits to this chain alone, and an
AuxPoW as merged-mining software makes it is checked only against recorded blocks (one of Dogecoin and three of Namecoin, one of them with its work); a difficulty adjustment in the protocol crates (it is the devnet's:
6.3); a network configuration file. Of items 13 to 18,
as implemented: the gas costs are placeholders (a signature verification is 50,000); every undo
record of the current chain is kept, none is pruned; the wallet, which is not told which recipients have a
record, budgets for all of them being new.
Storage format 1 uses a single `storage_format` row in `chain_meta`. Its value is the four bytes
`SNPQ` followed by the version as a big-endian `u64`. Only an empty database can be initialized.
Opening an existing database requires an exact match. The proof and its prover are in
`prover/crates/circuit_proofs`, on the nightly toolchain, and its verifier in `crates/starknet-pq-proof-verifier`,
on stable.

Contents:
1. Discovery
2. RPC and message handling
3. Header sync and gap filling
4. Node work per message
5. Transaction pool and storage
6. Block production
7. Open: reorgs, sync without a state root, chain proofs, block interval
8. Fast sync

---

## 1. Discovery

### 1.1 Based on Ethereum's Rust code

- **Crate:** [`discv5`](https://github.com/sigp/discv5) (Sigma Prime). Version 0.12.0, Apache-2.0,
  maintained. It implements Ethereum's Discovery v5, used by every Ethereum consensus client.
- **No libp2p.** libp2p is only an optional feature of the crate (`libp2p`), which we leave off.
- **How it works:**
  - Each node publishes a signed **Node Record (ENR)**: public key, IP, ports and extra key-values.
  - Nodes find each other via a Kademlia routing table over UDP.
  - New nodes start from a few hardcoded **bootnode** ENRs.
- **What we get ready-made:**
  - Peer finding and a routing table.
  - Subnet limits: max 2 nodes per /24 per bucket and 10 per table.
  - A rate limiter and per-IP limits.
  - A ban list with ban durations.
  - External-IP detection behind NAT.
- **Reference for the connection manager:** reth's peer manager (`reth-network`, `PeersConfig`: slot refill,
  backoff, bans, persisted peers, reputation). MIT/Apache, but tied to reth types, so we copy the design
  rather than depend on it.
- **Optional later:** EIP-1459 DNS node lists (`reth-dns-discovery`), a signed node list published in DNS TXT records.
  No crawler to run.

### 1.2 What we change or add

| Item | Change |
|---|---|
| Protocol ID | Replace `"discv5"` with our own `ProtocolIdentity`, so our network can't mix with Ethereum's |
| Node record (ENR) | Add our network ID, our transport (TCP) port, and `H(pq_pubkey)` (32 B) |
| Table filter | `table_filter`: accept only records with our network ID |
| Bootnodes | 2–3 ENRs of our own testnet nodes (in place of DNS seeders) |
| Connection manager (ours, small) | Take discovered nodes and keep ~8 outbound connections + an inbound cap; backoff and bans after reth's design |
| Session authentication (ours) | After the TLS handshake: hybrid signature (SLH-DSA + a classical signature) over the TLS session exporter. Check the classical key against the peer's ENR (secp256k1: discv5 sessions support no other key) and the PQ key against `H(pq_pubkey)` |
| Bans | The node's policy, not a protocol rule (4.8): only for an invalid signature on a transaction, for a **configurable duration** (`ban_duration`); never for relaying a block that turns out invalid |

There is no DNS seeder of our own, no address book of our own, and no `RequestAddresses`/`Addresses` messages.

Open:

- Transport: **decided: one TCP connection per peer**, its messages written whole in the order queued, with a
  limit on what a node queues to a peer (1.4).
- Post-quantum scope of the network (1.3), including session authentication: its design. Its post-quantum
  signature is SLH-DSA (hash-only, like the rest of Starknet L1).
- Inbound cap.
- **Wallet connections.** A wallet is a full peer today: TLS, session authentication, a `Handshake` with tip and
  work. Each takes an inbound slot, so many wallets (or one party posing as many) can fill the slots that producers
  need: a DoS risk, and an eclipse risk against the inbound cap. To decide: a separate slot class for peers with
  `relay_txs` not set (its own cap, evicted first, no header sync served beyond what they ask), or a separate
  submission endpoint outside the peer protocol. The second exists: the JSON-RPC API (`starknet-pq-api`),
  whose clients are not peers and take no slot. Still open: whether the peers without a pool that remain
  (explorers, observers, a wallet that runs its own node) get a slot class of their own.
- **What a ban is keyed by.** Bans are by IP (4.8): that hits everyone behind a carrier-grade NAT, and is cheap to
  dodge with many addresses. The alternative is banning by node ID or by the hash of the PQ key, which costs a new
  identity to dodge; or both.
- Bootnodes (keep simple): a few fixed ENRs in the network config; who runs them on testnet.

### 1.3 Disclaimer: post-quantum networking

- **It is outside the post-quantum scope so far.** That scope is proofs, consensus, signatures, accounts and the
  hash function, not the network layer.
- **Safety doesn't depend on the network.** Everything relayed is checked by the receiver: block headers by PoW, transactions by their signatures, nonces and balances by the node's own execution.
  A peer can't make a node accept anything false, and all relayed data is public.
- **What we do make post-quantum:**
  - key exchange: hybrid `X25519MLKEM768` (rustls with aws-lc-rs);
  - peer session authentication: our own hybrid PQ signature step (rustls offers no SLH-DSA signature).
- **What stays classical:** discovery node records. ENRs are capped at 300 bytes and signed with secp256k1 (the
  ENR format also allows Ed25519, but discv5 sessions need secp256k1, so nodes use only that). An SLH-DSA
  signature (7,856 B at the 128s parameters) doesn't fit, so a record carries no post-quantum signature;
  its secp256k1 signature is what binds the hash of the post-quantum key (1.2) to the node. This is a cost of
  reusing discv5; no production chain has a post-quantum network layer.
- **Worst case for a quantum attacker:** forge node records and try to surround a node (eclipse), i.e. a
  **liveness** attack: delay or hide blocks. **Not** forging blocks or transactions, or stealing funds.
- **Status:** accepted for testnet. Before mainnet, decide whether the P2P layer stays out of the
  post-quantum scope, and whether classical discovery records are acceptable.

### 1.4 Transport: one connection per peer

**On the wire.**

- The dialer opens one TCP connection and sends the preamble: the magic `SNPQ` and its network ID, 12 bytes. The
  acceptor reads it within `preamble_timeout` (5 s). Another network, another protocol, or silence closes the
  connection without a reply.
- Everything after the preamble is messages, in both directions, each in a frame: a `u32` little-endian length and
  the message's encoding. A frame is written whole, so messages arrive in the order they were queued. A length over
  `MAX_MESSAGE_BYTES` (64 MiB) ends the connection before any of the frame is read, and so does a message that does
  not decode. The reader's buffer grows as a frame's bytes arrive, so a peer does not make a node hold more than it
  has sent.
- The class of a message is `Message::channel()`: *bulk* for the replies that carry transactions, transaction
  lists and proofs, *control* for the rest. It is not on the wire and not a priority: it says how the receiver
  treats the message ("Reading").

**Writing.** One writer task per peer writes one queue, first in, first out. A message therefore waits for the bytes
queued before it, so the node bounds them: while 1 MiB or more (`SEND_QUEUE_BUSY_BYTES`), or 64 messages or more, are
queued to a peer and not yet written, the peer's send queue is *busy*, and the node does not handle that peer's next
request ("Reading"). The requests a peer sent wait as requests, which are small, and not as replies. A megabyte is
80 ms at 100 Mbit/s and 0.8 s at 10 Mbit/s; Bitcoin Core stops at the same size. Three things the limit does not do:

- It is a threshold, not a size limit. A reply of any size is queued when the queue is under it, and then nothing
  more is answered until the peer has read the queue down. So a message can wait for 1 MiB and one whole reply, and
  a reply can be large: up to `MAX_MESSAGE_BYTES` at the protocol's worst. Nothing interrupts a message once begun.
- It holds back the peer's requests, not the node's own messages. Announcements and the node's
  requests are queued whatever the load, and the queue takes 256 messages in all; a peer whose queue is full is
  dropped as stalled.
- It bounds memory too: without it a peer that asks for much and reads slowly makes the node hold every reply.

**The kernel's send queue.** The kernel's socket buffer is a second queue ahead of a message, first in, first out, and
Linux lets it grow to megabytes on a busy connection. Both ends therefore set `TCP_NOTSENT_LOWAT` to 16 KiB
(`SEND_QUEUE_LOW_WATER`), which limits the data the kernel holds *unsent*; it does not limit the data in flight, so
throughput is not affected. With it, the node's limit is the one that counts. On a system without the option (the
code sets it on Linux only) a message can wait behind a socket buffer of data as well.

**Reading.** A reader task per peer reads the messages. A bulk message is a reply, and goes straight to the service
loop. A control message goes to the peer's *gate* task, which passes the peer's control messages to the service loop
in order and one at a time: the next goes once the loop has handled the one before and queued what the node sends
in answer, and the peer's send queue is not busy (2.0, "Replies wait for the peer to read"). One at a time is what
makes the limit hold: the reply to a request is counted before the next request is looked at. The reader never
waits for the send queue. That matters because the connection is shared: our reader must keep reading the peer's
replies to us while our own send queue to it is busy, or two nodes that each waited for the other's replies would
stop. What waits for the gate is bounded: at most 4,096 control messages or 8 MiB on the wire (a single message may
exceed the bytes when it is alone), and a peer further ahead than that is disconnected. An honest peer's requests
are a few hundred of about a kilobyte each (`max_sync_txs_per_pass` at 32 hashes a request).

**The end of a connection.** A connection ends when its reader meets the end of the stream or an error, or its writer
fails a write. Either tells the gate, and the gate reports the end to the service loop after the control messages
read before it, so a peer that sends a message and closes has the message handled. Two limits keep a peer that is
gone from being served:

- Once the connection has ended, the gate does not wait for a busy send queue, which a peer that is gone does not
  read down: it reports the end in place of the message that would wait, and the messages behind it are dropped.
- After a failed write, what was queued is not written and no longer counts; what the node queues to that peer from
  then on is counted and dropped. So the node answers at most a queue's worth of the requests it had already read,
  1 MiB or 64 messages, before the end is reported. A message queued to a peer whose writer has ended is not a
  stalled queue.

**Accepting.** The connection manager decides when the connection is accepted, before a byte is read from it: not an
IP that is banned, at most `max_inbound` (32) connections in all, at most `max_inbound_per_ip` (10) from one IP, and no
limit per IP for a loopback address, so a development network on one machine is not held to it. An accepted connection
holds its place from then until it closes, whether or not it completes its preamble, so the tasks that wait on strangers
are at most the cap. A connection that fails its preamble or its session authentication frees the place at once; it is
not a ban, which stays for an invalid authorization (4.8).

**Open: priority between messages.** A message waits for everything queued to the peer before it; no kind goes ahead
of another. Bitcoin Core and the execution layer of Ethereum do the same on their one connection. The alternative is
to cut messages into small frames in two classes and write the control frames first, which needs
`TCP_NOTSENT_LOWAT` to have any effect. Measured on a model of a bottleneck link kept full of 1 MiB replies to the
same peer (real TCP sockets, 10 ms one way, a 256 KiB first-in first-out queue, no packet loss), the median delay of
a block announcement was 33.5 ms at 100 Mbit/s and 239 ms at 10 Mbit/s with 16 KiB frames and priority, against
194 ms and 1,803 ms with whole messages, no priority and default kernel buffers, and 12.8 ms with no load. What is
built, whole messages with the kernel limit and the 1 MiB limit, is not measured; by the arithmetic above an
announcement waits for up to about a megabyte. The wait is a metric, `spq_message_send_wait_seconds`
(`docs/DEVNET.md`): if it shows `BlockAnnounce` waiting on a stressed network, add
the priority.

---

## 2. RPC and message handling

What a node **sends** when it receives each message. The local work in between (signature verification, pool,
validation, execution) is section 4.

### 2.0 RPC

**Discovery side**, handled by the `discv5` crate over UDP. Nothing for us to define:

- `PING` → `PONG`: liveness, and learning our external IP.
- `FINDNODE(distances)` → `NODES(List[ENR])`: discv5's equivalent of `GetAddresses → List[address]`. An ENR holds IP,
  ports, public key and our network ID.

**Connection side**, ours, on our transport (one TCP connection, 1.4), once per peer:

- `Handshake(version, network, relay_txs, tip, work)`, followed by session authentication (1.2).
  - `version`: protocol version. Both sides use the highest version both support (versioned flow registry).
    The node speaks protocol 1. It disconnects a peer that offers no common version.
  - `network`: network ID (testnet, mainnet…). A mismatch → disconnect.
  - `relay_txs`: whether the node wants transaction announcements, as the `relay` flag of Bitcoin's `version`
    message. It is not a permission: **any peer may send transactions to any node**, whatever its own flag.
    - Set (a **pool peer**): the node keeps a transaction pool: producers and relays. We send it `TxAnnounce`, and
      blocks right after the cheap header checks, since it holds most of a block's transactions already.
    - Not set (a **non-pool peer**): wallets, explorers, observers. We send it no transaction announcements, and
      blocks only after we validated them.
    - Whether a node *produces blocks* doesn't matter to its peers, so it isn't in the handshake.
  - `tip`: hash of the peer's best block.
  - `work`: the peer's **total accumulated proof of work** up to its tip, i.e. the sum over its chain of the expected
    number of hash attempts per block (from each block's difficulty target). A 256-bit number, as Bitcoin's
    chain work is (decided 2026-12-09): a block of target `t` in full adds `2^256 / (t + 1)`, rounded down,
    computed as Bitcoin does. On the wire and in the store it is 32 bytes, little-endian. The sum is exact and
    is never capped: a block of the hardest target a header holds, 2^64 (6.1), is below 2^192 hashes, so
    the work of a chain of fewer than 2^64 blocks is below 2^256.
    - Fork choice is by most work, not by height. A long chain of low-difficulty blocks has more height but
      less work, so height can be faked cheaply and work can't.
    - It tells us whether this peer has a better chain than ours, and so whether to sync from it. The claim is
      unverified until we download and check the headers.

**Producing side**, ours:

| RPC | Response | Use |
|---|---|---|
| `TxAnnounce(List[tx_hash])` | (none) | transaction relay; any peer may send it, and it is sent only to pool peers |
| `GetTxs(List[tx_hash])` | `Txs(List[tx])` + `NotFound(List[tx_hash])` for the ones not held | fetching announced transactions, any copy of each |
| `GetListedTxs(List[tx_entry])` | `Txs(List[tx])` + `NotFound(List[tx_hash])` for the entries whose copy is not held | fetching the transactions of a block: each entry names the copy the block lists, signed by its keys (item 35) |
| `GetBodies(List[tx_hash])` | `Bodies(List[body])` + `NotFound(List[tx_hash])` for the ones not held | the bodies of transactions, without their authorizations: any node serves them, and a node asks for them when it syncs an interval from proofs (8.5, 8.7) |
| `GetProvenRanges(after)` | `ProvenRanges`: the ranges of the replier's proven chain that start after `after`, up to its next checkpoint or its latest chain proof, each with its last block and its records, and that proof; or nothing | fast sync (8.5): every node serves it; a node with a verifier sends it once it is synced, and one that is behind, with its proven chain ending at its tip, sends it when a peer's handshake claims more work |
| `BlockAnnounce(header, aux_pow, List[tx_entry])` | (none) | a block is relayed as its header, its AuxPoW (6.1) and its transaction list, not the full block |
| `GetHeaders(locator, stop_hash?)` | `Headers(List[(header, aux_pow)])` | unknown parent, sync (section 3) |
| `GetBlockTxHashes(List[block_hash])` | `BlockTxHashes(List[(block_hash, List[tx_entry])])` + `NotFound(List[block_hash])` | the transaction list of a block known only by its header (section 3) |

- `tx_entry` starts with the 32-byte transaction hash (`tx_hash`), then the sender list and the guardian list.
  Each list begins with a one-byte count from 0 through 12. A key takes one scheme byte and
  32 public-key bytes. Keys increase strictly within a role by scheme tag and then key bytes.
  A key shared by both roles appears in both lists. Entries occupy 34 to 826 bytes. The codec
  preserves empty lists. The current executor requires one key per role in the body's signer
  set and zero in the other roles. It derives the key hashes for the current account checks.
- `tx` = body + authorization, in the encoding of the account design (items 28 to 31 and 34): the authorization is
  the byte of its signer set (0 owner, 1 both, 2 guardian), then the signatures of that set, the owner's first, each a
  public key and a signature over the body's hash under it. The signatures are verified once, on arrival, and not again
  (4.4); that their keys are the ones the **sender's config** in force asks for is a state rule the executor
  checks with the hashes of those keys (item 30).
- The body, in the order it is encoded: the version, the network, the sender, the nonce, `price` (the most it
  pays per unit of gas), `priority` (the most of `price` that goes to the producer), the signer set,
  the action (transfers, a config change or an alert) and the optional metadata (item 36). A transfer is
  `(address, amount)`, with a positive amount (4.1). No field bounds its gas: the encoding's caps do (item 33).
- What a transaction pays per unit of gas in a block with base price `base_price`: the base price, which is
  burned, and `priority_fee = min(priority, price − base_price)`, which goes to the producer. Never more than
  `price`.
- `tx_hash` = hash of the body, **without the signature** (`H`, the protocol's one hash function). A block commits to which
  transactions it holds, and to the keys that signed each copy it holds (`tx_entry`, item 35), not to which
  signature bytes were relayed.
- The header commits to the ordered list of `tx_entry` by a simple Merkle root (6.1).
- `locator` = Bitcoin's block locator; see section 3.
- **Anyone can send a transaction.** A wallet connects like any other peer (with `relay_txs` not set) and sends
  `TxAnnounce`; the node fetches the transaction with `GetTxs` as from any peer. There is no separate submission
  protocol and no list of who may send. This is how Bitcoin works: any peer may send `inv` / `tx`, and a node
  accepts a transaction on its own checks, not on who sent it. What limits abuse is the check against the state,
  made before the authorization is verified, and the node's policy: rate limits, and a ban for an invalid
  authorization (2.2).
- **One message for many hashes.** The rules below announce and request transactions one `tx_hash` at a time. Hashes that one
  event announces to a peer, or asks of it, one after the other go in one `TxAnnounce`, `GetTxs` or `GetListedTxs`, up
  to 1,024, 32 and 32 a message. A control message of another kind to the peer in between starts a new one, so the
  messages keep the order the rules give them. A node sends a peer's messages through a queue of bounded length and
  drops a peer whose queue is full, so one message per transaction drops peers whenever an event touches many
  transactions: a reply that brings a block's transactions into the pool (2.2 step 4), as every reply does for a node
  that catches up, or a peer that goes away with many requests in flight (2.2 step 7).
- **Replies wait for the peer to read.** The bulk messages a node sends a peer are all replies to requests the peer
  sent, one reply a request. A node handles a peer's control messages one at a time, and the next only while less
  than 1 MiB and fewer than 64 messages are queued to that peer and not yet written (1.4, "Writing"), whatever the
  message. So a peer that asks for more than that, as a sync's pass does (3.5), is served as fast as it reads and
  never dropped for it: its requests wait in order in a bounded backlog (1.4, "Reading"), and while the queue is
  busy the peer's other control messages wait behind them too. The peer's bulk messages, its replies to us, are
  passed on without such a wait, and the connection's reader never waits for the send queue, since two nodes that
  each waited for the other's replies would stop. A peer whose backlog passes its limit is disconnected. The node's
  own messages to a peer are queued whatever the load, up to 256 messages in the queue; a peer whose queue is full
  is dropped.
- Open: short transaction IDs in `BlockAnnounce` (Bitcoin's BIP 152).

### 2.1 Received `Handshake`

1. Wrong `network`, or no common `version` → disconnect.
2. Otherwise reply with our own `Handshake` and run session authentication. Remember the peer's `relay_txs`.
3. Peer's `work` > ours → `GetHeaders(locator)` to it (sync, section 3).

### 2.2 Received `TxAnnounce(List[tx_hash])` (from any peer)

Per `tx_hash`:

1. We already hold the transaction (its signature verified) → ignore, unless we hold it only with a reverted or
   pending block: then it is offered to the pool from the data we hold, with no fetch (5.3 E10), and the announced
   copy is fetched (step 3) if the pool refuses it for a rule, which may be of its keys. A pending block that misses
   a copy of it, signed by the keys it lists, makes the announcer a source of that copy whatever we hold (step 2 or
   3). A `txs` row that holds the body alone (8.7) has nothing to offer: while a pending block lists it or a block of
   the current chain includes it, it is left as it is; once none does, it does not count as held, and the announced
   copy is fetched (step 3). An earlier invalid signature of the same `tx_hash` does not count: the hash excludes the
   signature, so another signature of the same body may be valid (section 5).
2. We already requested it from another peer → remember this announcer as a fallback, and wait.
3. Otherwise → `GetTxs` to the announcer (one request for all the hashes of the announcement that reach this step;
   `GetListedTxs` with the entry of the copy a pending block misses, for one a pending block misses).
   An **outbound** announcer (we dialed it) is asked at once. An **inbound** one (it dialed us) is asked only
   `inbound_tx_request_delay` after it announced, 0.3 seconds as **a placeholder** (Bitcoin waits 2 seconds);
   an outbound peer that announces the transaction meanwhile is asked at once, and the inbound announcers
   become its fallbacks when their delay ends. Any address can connect inbound and announce every transaction
   first: asked at once and silent, it would hold each one back by `request_timeout`, having sent nothing
   invalid. The cost is that a transaction only inbound peers announce, a wallet's among them, is fetched
   that much later at every hop.
4. The returned transaction is checked in this order: its nonce is the account's nonce, the
   balance covers the most it can cost, and only then its authorization. All three pass → it is **valid on our
   tip's state** and enters the pool → `TxAnnounce` to **all pool peers except those that announced it to us**.
   Not to non-pool peers.
5. Invalid authorization → *policy:* **ban** the announcer for `ban_duration` → `GetTxs` to the next fallback
   announcer.
6. Not valid on our state → don't forward. **No penalty**: the peer may be on another tip.
   - Its nonce is already used on our chain, its nonce is ahead of the account's, or the account does not have
     enough balance → drop it, with its authorization not verified.
   - It has the same nonce as our pool transaction and would not replace it (a stronger signer set, or the
     same set with both `price` and `priority` higher by the margin; item 34) → drop it, with its
     authorization not verified (4.4 step 4). If another producer
     puts it in a block, the node fetches it with that block (2.5 step 5).
7. `NotFound` or timeout → `GetTxs` to the next fallback announcer, or `GetListedTxs` with the entry of the copy
   a pending block misses, if one does (4.5 step 5). A `NotFound` for an entry first asks the same peer for any
   other entry a pending block misses that it has not declined (2.5 step 5).

### 2.3 Received `GetTxs(List[tx_hash])` or `GetListedTxs(List[tx_entry])`

1. Reply `Txs` with every requested transaction we hold whose signature we verified: in the pool, in a block, in
   `held_for_pending` (5.2), or in `waiting`. We never serve a transaction whose signature we haven't verified, so a
   `txs` row that holds the body alone is not served: we hold no authorization of it. Its body is served by
   `GetBodies` (8.7). For `GetListedTxs`, each entry is served the copy signed by its keys, from the same places,
   and never another copy: the requester would refuse it (4.4).
2. Add `NotFound(List[tx_hash])` for the rest. A pool peer forwards blocks before holding all their transactions,
   so this happens.

### 2.4 Received `GetBlockTxHashes(List[block_hash])`

A peer can request up to eight blocks at once. Each block's transaction list holds at most
8,192 entries on the wire. The same list limit applies to `BlockAnnounce`. The network can
set a lower limit for block production and validation. Eight lists of the maximum size and
space for eight missing hashes require 54,133,289 bytes, within the 64 MiB frame limit.

1. Reply `BlockTxHashes` with the transaction list (each hash with its public keys, item 35) of every requested block we
   store or hold as pending (the receiver checks each list against the header's commitment).
2. Add `NotFound(List[block_hash])` for the rest.

### 2.5 Received `BlockAnnounce(header, List[tx_entry])`

1. Block already known → ignore. One exception: if it is still pending here, the announcer is another source of
   the transactions it lacks (step 5; 4.5 step 1).
2. Parent unknown → don't store, don't forward → `GetHeaders(locator)` to the announcer. The gap is filled as in
   section 3.
3. Invalid proof of work (the AuxPoW is no proof of work of this header with the target's work, 6.1), or the
   transaction list doesn't match the header's commitment → drop, disconnect (no ban). A failed AuxPoW says
   nothing about the block: the block is not marked invalid, and is accepted when it comes with a good AuxPoW.
4. Check the signer counts of each committed entry before requesting missing copies. The current
   format permits one sender, one guardian or one of each. If any entry has neither or more
   than one key in a role, mark the block invalid without penalizing the peer. The same applies
   if a held transaction fails a stateless check such as price or positive amounts (4.5).
5. Transactions missing → **send** `GetListedTxs` with their entries to the announcer, and **don't wait** for the
   reply before step 6.
   - `NotFound` for some → a transaction that pending blocks list under other keys too, with a copy of another
     entry still missing, is asked of the same peer for that entry, one entry it has not declined at a time: it
     may hold either copy. Then → `GetListedTxs` to another peer that announced the same block. With no other announcer yet,
     the request is dropped, and the next peer to announce the block, or to list its header in a sync, is asked
     (4.5 step 1): at once for an announced block, and within the sync's window for a listed one (3.5 step 4).
     Until then the node asks the block's announcers again by itself, every `request_timeout` (4.5 step 5): a
     peer that forwarded the block before it held the transactions (step 6) holds them once it has validated
     the block, and tells nobody.
   - Invalid signature → ban that peer (policy). The block stays pending until a valid signature arrives.
6. First block we received at this height, and our current chain has no block at that height (4.5 step 6) →
   `BlockAnnounce` to **all pool peers except the peer it came from**, right now, in parallel with step 5 and
   before validation, so the fetch delay doesn't compound across hops. Otherwise → don't forward now.
7. The block is validated, **state included**, and joins our current chain (it extends the tip, or we switch to its
   branch; 4.5 step 10, 4.6):
   - we forwarded it in step 6 → `BlockAnnounce` to **all non-pool peers**;
   - we did **not** forward it in step 6 (it was not the first at its height, or our chain already had a block
     there) → `BlockAnnounce` to **all peers**,
     pool and non-pool. This holds for any block that becomes part of our chain, a plain extension of the tip
     included: if the first block at a height turns out invalid, the valid competitor must still reach pool peers.
8. Invalid → drop. **No ban**: the peer may have relayed it honestly before validating. A block of a side
   branch is stored without state validation and is not forwarded.

### 2.6 Received `GetHeaders` / `Headers`

See section 3 (header sync and gap filling).

### 2.7 Own block found: a proof of work for a candidate

A miner hands the proof in with `submitauxblock` (6.8); nothing of it comes from a peer.

1. The block hash is not a candidate the producer remembers on the current tip → the call is refused: the
   tip moved, or the proof is late (6.5).
2. The proof fails (6.1) → the call is refused. The candidate stays: another proof may complete it.
3. `BlockAnnounce(header, aux_pow, List[tx_entry])` to **all peers**, pool and non-pool: we validated it ourselves.
4. Serve the `GetListedTxs` and `GetTxs` that follow (2.3).

### 2.8 End-to-end examples

Who sends what to whom in common situations. Notation:

- `P1…P4` = producers (pool peers).
- `N` = a non-pool peer.
- `W` = a wallet.
- `New` = a node syncing from genesis.
- `[...]` = local work.

#### Connection setup

```
P1 ── Handshake(version, network, relay_txs, tip, work) ──▶ P2
P2 ── Handshake(version, network, relay_txs, tip, work) ──▶ P1
P1 ⇄ P2  session authentication (hybrid PQ signature, 1.2)
[both: agree version → register that version's flows]
[if P2's total work > ours → start sync, section 3]
```

`relay_txs` decides how blocks are forwarded to this peer: a pool peer gets them after the cheap header checks, a
non-pool peer only after validation.

#### A transaction enters the network

```
W  ── Handshake(relay_txs = false) ⇄ P1      (a wallet is a peer like any other)
W  ── TxAnnounce(t) ──▶ P1
P1 ── GetTxs(t) ──────▶ W
W  ── Txs(t) ─────────▶ P1               [valid on the tip's state; verify signature → pool]
P1 ── TxAnnounce(t) ──▶ P2, P3           (not to W)
P2 ── GetTxs(t) ──────▶ P1
P1 ── Txs(t) ─────────▶ P2               [verify signature → pool]
P2 ── TxAnnounce(t) ──▶ P3, P4           (not to P1: it announced t to P2)
P3 [already fetching t from P1 → ignores P2's announce, keeps P2 as a fallback source]
```

Each node downloads the signature **once** and forwards only **after** verifying it and admitting the transaction to its
pool, which means it is valid on the node's own tip.

#### A producer finds a block, peers already hold its transactions (the common case)

```
M  ── createauxblock(address) ──▶ P1     (M = a miner on P1's mining calls, 6.8; it is no peer)
M  [finds a proof of work for the hash of the candidate B]
M  ── submitauxblock(B, proof) ──▶ P1
P1 [proof ok → block B]
P1 ── BlockAnnounce(B) ──▶ P2, P3, N     (P1 validated B, so it goes to all its peers)
P2 [PoW ok, holds all transactions]
P2 ── BlockAnnounce(B) ──▶ its pool peers     (right after the cheap checks)
P2 [B extends the tip → apply to the state: nonces and balances ok]
P2 ── BlockAnnounce(B) ──▶ its non-pool peers     (only after validation)
```

No transaction traffic at all: a block is a header plus its transaction list, each hash with the public keys
that signed it.

#### A block arrives with a missing transaction

```
P2 ── BlockAnnounce(B: t1, t2, t7) ──▶ P3
P3 [PoW ok; holds t1, t2; t7 missing → B is pending]
P3 ── BlockAnnounce(B) ──▶ its pool peers     (forwarded before validation)
P3 ── GetListedTxs(t7) ──▶ P2                     (from the announcer)
P2 ── Txs(t7) ─────▶ P3                           [verify t7's signature → validate B → apply B]
P3 ── BlockAnnounce(B) ──▶ its non-pool peers
```

#### The announcer doesn't hold the transaction either *(policy)*

A pool peer forwards a block before validating it, so it may not hold all its transactions yet:

```
P2 ── BlockAnnounce(B) ──▶ P3        (P2 itself is still fetching t7)
P3 ── GetListedTxs(t7) ──▶ P2
P2 ── NotFound(t7) ──────▶ P3
P3 ── GetListedTxs(t7) ──▶ P4        (P4 also announced B to P3)
P4 ── Txs(t7) ───────────▶ P3
```

With no other announcer, P3 asks P2 again after `request_timeout` (4.5 step 5). Nothing else would tell it
that P2 holds `t7` by then: P2 announces a transaction when it pools it, and `t7` joined P2's chain with B.

```
P2 ── BlockAnnounce(B) ──▶ P3        (P2 itself is still fetching t7; P3's only peer)
P3 ── GetListedTxs(t7) ──▶ P2
P2 ── NotFound(t7) ──────▶ P3
P2 [t7 arrives → validate B → apply B]           (t7 is in B: not pooled, not announced)
P3 ── GetListedTxs(t7) ──▶ P2        (`request_timeout` after the first request)
P2 ── Txs(t7) ───────────▶ P3        [verify t7's signature → validate B → apply B]
```

#### A node without a pool

```
P1 [validated B]
P1 ── BlockAnnounce(B: t1..t200) ──▶ N
N  ── GetListedTxs(t1..t200) ─────▶ P1     (N holds no transactions)
P1 ── Txs(t1..t200) ──────────────▶ N      (P1 holds all: it validated B before announcing)
N  [validate, apply] ── BlockAnnounce(B) ──▶ its peers (after validation)
```

#### Unknown parent

```
P2 ── BlockAnnounce(B102) ──▶ P3            (P3 doesn't know B101)
P3 [don't store, don't forward]
P3 ── GetHeaders(locator) ──▶ P2
P2 ── Headers(B101, B102) ──▶ P3            [check links + headers]
P3 ── GetBlockTxHashes(B101, B102) ──▶ P2
P2 ── BlockTxHashes ─────────────────▶ P3      [check each list against its header's commitment]
P3 ── GetListedTxs(B101's missing) ──▶ P2   (block by block)
P3 ── GetListedTxs(B102's missing) ──▶ P2
```

Each block received this way is then handled like a `BlockAnnounce` (forwarding included).

#### New node sync from genesis (testnet: no snapshots)

```
New ── Handshake ──▶ P1                      (learns P1's tip + total work)
New ── GetHeaders(genesis) ──▶ P1
P1  ── Headers(1..k) ────────▶ New           (repeat until P1's tip)
New ── GetBlockTxHashes(1..j) ──▶ P1
New ── GetListedTxs(block 1) ──▶ P1          (block by block)
P1  ── Txs ──────────────────▶ New           [verify signatures, validate, apply block 1 to the state]
...  until the tip
New [synced] → handles BlockAnnounce / TxAnnounce like any node; starts mining (if a producer)
```

#### Two blocks at the same height

```
P1 ── BlockAnnounce(A, height 100) ──▶ P3     first at 100 → forward; extends the tip → apply
P2 ── BlockAnnounce(A', height 100) ─▶ P3     second → stateless checks, store, do NOT forward;
                                              its nonces and balances are NOT checked
...
P4 ── BlockAnnounce(C, height 101, parent A') ──▶ P3
P3 [A' chain now has more work → switch: revert A, apply A' then C, checking nonces and balances]
P3 ── BlockAnnounce(A') ──▶ peers             (forwarded now that P3 switched to it)
P3 ── BlockAnnounce(C) ───▶ peers
```

Peers that never got A' and receive C fall into 2.5 step 2 (unknown parent → `GetHeaders`).

#### Reorg

```
P3 switches from chain …A to chain …A'–C
P3 ── GetListedTxs(entries of A'/C that P3 lacks) ──▶ announcer         (before the switch: a block
                                                                         with a missing transaction is pending)
P3 [revert A: from its undo record]
P3 [apply A', then C: every nonce and balance checked]
```

Transactions of the abandoned block A go back to P3's pool if they are still valid on the new chain and not included
in it. Nothing is sent for this.

#### A fork that fails state validation

```
P3 on chain …A–B.  Stored side branch A'–C'–D' gets more work.
P3 [revert B, A; apply A' ok; apply C' → a transaction has a wrong nonce]
P3 [mark C' and D' invalid; A' alone has less work than A–B → revert A', apply A, B again]
```

No message is sent and nobody is penalized: the peers that relayed C' forwarded it before, or without, validating its
state. The PoW on C' and D' is the cost of this to whoever made them.

#### Invalid signature

```
X  ── Txs(t, invalid signature) ──▶ P1
P1 [verify fails] → ban X for ban_duration, disconnect
P1 ── GetTxs(t) ──▶ next announcer of t (if any)
```

If a pending block needs `t`, it stays pending until a **valid** signature arrives from one of its announcers, or until
it is forgotten.

#### Invalid block relayed

```
P2 ── BlockAnnounce(B) ──▶ P3       (B passes PoW, fails a later rule, e.g. a sender's balance is too low)
P3 [validation fails] → drop B; do NOT forward to non-pool peers; NO ban of P2
```

P3 may already have forwarded B to its pool peers. Each of them rejects it the same way.

---

## 3. Header sync and gap filling

Copied from Bitcoin's **headers-first sync** (Bitcoin Core since 0.10, 2015). One mechanism covers three situations:

| Situation | Trigger |
|---|---|
| A block arrives whose parent we lack (gap of 1 block or of thousands) | `BlockAnnounce` with an unknown parent (2.5 step 2) |
| A peer has a better chain | Its `work` in the `Handshake` is higher than ours (2.1 step 3) |
| A new node joins | It knows only genesis (testnet: no snapshots, replay from genesis) |

### 3.1 Messages

- `GetHeaders(locator, stop_hash?)` → `Headers(List[(header, aux_pow)])`
- then `GetBlockTxHashes(List[block_hash])` → `BlockTxHashes` + `NotFound` (2.4)
- then `GetListedTxs(List[tx_entry])` → `Txs` + `NotFound` (2.3)

`Headers` carries each header with its AuxPoW, and no transactions. A block's transaction list can be long, so it
is fetched separately, after the header chain's links and each header's target, proof of work and base price were
checked (3.5 step 1). An AuxPoW is at most 18,490 bytes (a coinbase transaction of up to 16,384 bytes and two
Merkle branches), so a reply of 2,000 headers is at most about 37 MB; an AuxPoW from a miner that works on this
chain alone is under 250 bytes.

### 3.2 The block locator: how to walk back without knowing the missing hashes

We don't send the hashes we're missing; we send hashes we **have**. The peer holds the full chain and finds where
ours and its own meet.

The locator lists blocks **from our best chain**, from the tip backwards:

- the **10 most recent**, one by one;
- then with a **doubling step** (2, 4, 8, 16, … blocks apart);
- **always ending with genesis**.

```
locator = []
step = 1
h = tip_height
while h > 0:
    locator.append(hash_at(h))
    if len(locator) >= 10:
        step *= 2
    h -= step
locator.append(genesis_hash)
```

Size is about log₂(height) + 10 hashes: ~30 hashes (~1 KB) for a million blocks.

- The dense first 10 entries find a **recent** fork exactly. Recent forks are by far the most common.
- The doubling steps find an **old** fork in a few dozen hashes, at the cost of a few headers sent twice.
- Genesis guarantees a match on the same network.

### 3.3 Serving `GetHeaders` (the peer's side)

1. Go through the locator in order. The first hash on our best chain is the **fork point**. Nothing matches (not
   even genesis) → a different network → disconnect.
2. Reply `Headers` with our headers after the fork point, up to a maximum count (Bitcoin: 2,000) or up to
   `stop_hash`.

### 3.4 Examples

Our chain ends at block 100. A peer announces block 105, whose parent (104) we lack.

```
Our locator (heights): 100 99 98 97 96 95 94 93 92 91 | 89 85 77 61 29 | 0
                        └──────── 10 one by one ─────┘   └─ doubling ─┘  genesis
```

| Case | First locator entry on the peer's chain | Peer replies |
|---|---|---|
| A. Same chain, we're just behind | 100 | `Headers(101 … 105)`: all the middle blocks, in one round trip |
| B. We forked at 95 (our 96–100 are a side chain) | 95 | `Headers(96′ … 105)`: its branch from the fork point |
| C. We forked long ago, at 70 | 61 | `Headers(62 … )`: a few blocks before the real fork; we skip the ones we have |

### 3.5 Receiving `Headers`

1. The first header must link to a block we know (the fork point), and each next header to the previous one. Each
   must pass the header checks of a relayed block (4.5 step 3): the target its ancestors prescribe, its AuxPoW as
   that target's worth of work (6.1), the base price its parent prescribes, the height after its parent's (item 37), and a timestamp after its
   parent's and within the bound (6.3). Otherwise → drop, disconnect.
   The AuxPoW is kept with the queued header and becomes the block's.
2. Store the headers. We now know the peer's chain and its total work, before downloading any transaction.
3. The reply was full (= maximum count) → `GetHeaders` again, with a locator built from the **last header received**,
   so the peer continues from there. Repeat until a reply is shorter than the maximum: we've reached the peer's tip.
   A header stamped more than `F` ahead of the local clock (6.3) ends the listing where it stands, full reply or
   not: it and the headers after it are not taken, no further page is asked for, the peer is not penalized, and
   the work-claim check of 3.8 does not hold it to the work it claimed. The peer's next announcement of a block we cannot link
   lists them again.
4. **Download the blocks' transactions block by block**, in chain order, from the same peer: `GetBlockTxHashes` for
   the transaction lists (several blocks per request), then `GetListedTxs(the entries we lack)`. Each block then goes
   through stateless validation and is stored (section 4). Its nonces and balances are checked when it joins the
   current chain: at once if it extends the tip, otherwise when the new chain has more work and the node switches
   to it (4.6).
   - **A block that is already pending.** A header of the sync may be of a block the node holds as pending,
     from an announcement or from another peer's sync. The peer is then another source of it, and the block joins
     this sync's window like the others: what it lacks is asked for within the window's blocks in flight, not all
     at once. A peer's headers can cover every pending block; asking for all they lack in one go would queue more
     requests than a peer's send queue holds (2, "One message for many hashes"), which drops the peer at every
     redial. One pass asks for at most 4,096 transactions for the same reason (`max_sync_txs_per_pass`), or for
     one block's if that block alone lacks more; the rest of the window follows as its blocks are stored. A block
     that is in the window with every request for it given up (`NotFound`, a timeout) is asked for again when
     the peer lists it again: it goes back to the head of the sync's queue, so within the same caps.
   - **When a sync's block goes.** A sync's pending block can be forgotten, by age or past the held-bytes cap
     (4.5 step 8). A queued header whose parent is gone by the time its transaction list arrives (the headers linked in
     step 1, so this node forgot that parent) then ends the sync there, with no fault of the peer's: its queued
     headers are dropped, and the peer's next announcement of a heavier chain starts another sync, as on any
     chain the node falls behind. A page already asked for continues from the old position and may not link: if
     it does not, it is dropped when it arrives, again with no fault of the peer's.
     A page can also link and still hang from forgotten headers: the last header the peer sent is kept as the
     place a paused sync resumes from, and the headers under it are not. The Work rule (4.1) reads ancestor
     headers, so the target such a page must carry is then unknown. A header whose target cannot be computed is
     not judged by it: the sync ends there in the same way, and the peer is not disconnected for a wrong
     target. Its AuxPoW, checked against the target it carries, and its base price need no ancestor but the
     parent, so a header that fails either still disconnects the peer. The same holds for a block whose parent the node holds while an ancestor the rule reads is gone: it is handled
     as a block with an unknown parent (4.5 step 2).

*Later optimization* (Bitcoin): download blocks from **several peers in parallel**. Bitcoin uses a moving window of
1,024 blocks with at most 16 in flight per peer.

### 3.6 Small gaps vs big gaps

- **Small gap** (we missed a few blocks): one `GetHeaders` round trip, one `GetBlockTxHashes`, then `GetListedTxs` only for
  transactions we lack. These are usually few, since transaction relay already gave us most of them.
- **Big gap** (offline for days, or a new node): many `GetHeaders` rounds, then nearly every transaction is missing,
  so it's
  a bulk download. This is where parallel download pays off.
- **Forwarding during sync** *(policy)*: don't announce the historical blocks we fetch; peers already have them.
  Announce only our new tip once caught up. A block that arrived as a normal `BlockAnnounce` with a short gap is
  forwarded by the normal rules (2.5) once its gap is filled.

### 3.7 When is a node synced? *(policy)*

- Synced = the last `Headers` reply was shorter than the maximum, **and** every block up to that tip is validated
  and applied to the state. A listing that ended at a header stamped more than `F` ahead of the local clock (3.5
  step 3) counts as ended too, at the last header taken: the node does not accept the rest yet, so it is synced,
  and mines, on what it took.
- Bitcoin additionally treats a node as still syncing while its tip's timestamp is more than 24 h old.
- **Before synced: don't mine.** Mining is only on a fully validated chain. The node still serves what it has.
- **A sync request has a deadline.** The node waits for a peer's `Headers` and `BlockTxHashes` replies
  before it mines again, and any peer can start a sync at no cost: by claiming more work in its `Handshake`, or by
  announcing a block with an unknown parent, which is asked about before any proof of work is checked. A peer
  that has not answered a `GetHeaders` or a `GetBlockTxHashes` within `request_timeout` of the request is
  disconnected, and the node mines again if no other peer is mid-sync. Each request has its own deadline, counted
  from when it was sent. A sync can also wait with no request in flight: for the headers and pending blocks held
  from the peer to fall under their cap (3.8). That count includes the pending blocks the peer announced, which
  end without an event of the sync. So every tick looks at each sync again: the wait lasts at most until those
  blocks are forgotten (4.5 step 8), and what the sync asks for next has a deadline.

### 3.8 DoS: fake low-work header chains

- An attacker can fork from far back (even genesis), where difficulty was low, and send a long chain of cheap but valid
  headers to fill our memory.
- **Bitcoin's defenses:**
  - a built-in **minimum chain work** constant: a header chain isn't accepted until its total work exceeds it;
  - since v24 (2022), **headers presync**: download the peer's headers keeping only a compact commitment, check that
    their total work beats our chain, and only then download them again and store them.
- **How we handle it is open** (3.9). Candidates:
  - testnet: cap the headers we hold from a peer beyond our best chain until their total work exceeds ours, and
    disconnect a peer whose header chain ends with less work than it claimed in its `Handshake`;
  - mainnet: Bitcoin's presync.

### 3.9 Open questions

- Maximum headers per reply (Bitcoin's 2,000?).
- Parallel transaction download across peers: testnet or later?
- A `GetBlockBodies` message returning a block's transactions directly, to save the hash round trip when a node
  holds none of them (sync from genesis).
- The exact "synced" definition (tip age?).
- **Fake low-work header chains (3.8): how to handle them**, on testnet and on mainnet (cap per peer + work-claim
  check, a minimum-chain-work constant, or Bitcoin's presync).
- Sync from a snapshot (a node's own choice, outside the protocol) and a chain proof: section 7. Fast sync, by
  proofs of the signatures: section 8.

---

## 4. Node work per message

Section 2 lists what a node **sends** for each message. This section is the **local work** in between: the checks, the
state they read and change, and which storage event of section 5 (E1–E10) applies. Header sync (`GetHeaders` /
`Headers`) is section 3; block production is section 6. Choices that are the node's own and not rules of the protocol
are marked *policy*. Discovery traffic is handled by `discv5` (section 1).

### 4.0 State and where it lives

| State | Lives in (section 5) |
|---|---|
| Authorized transactions: body + authorization | table `txs` (5.1): in the pool or in a stored block; map `held_for_pending` (5.2, memory only): listed by a pending block and in neither. A `txs` row may also hold a body alone, with no signature verified: a sync of an interval from proofs writes one for a covered transaction the node holds no copy of signed by the keys its block lists, with those keys (8.5, 8.7) |
| Transaction pool: transactions valid on the tip's state, one per sender | maps `pool`, `by_sender`, `by_priority_fee` (5.2); membership persisted in table `pool_members` |
| Waiting transactions: verified, not in the pool, may be valid in another block or on another branch | map `waiting` (5.2), memory only, bounded, short TTL |
| Verdicts on authorizations | **authorized** = present in `txs`, with its authorization or as a body alone (8.7), or in `held_for_pending`; **invalid signature** = map `invalid_signatures`, keyed by `(tx_hash, H(authorization bytes))` |
| Stored blocks (all forks; stateless validation passed) and their total work | tables `headers`, `block_txs`, `tx_blocks` |
| Current chain and tip | tables `main_chain`, `chain_meta` |
| **Account state at the tip: balance, nonce, alert level and the time the alert was raised, per address** | table `accounts` (5.1), with the executor's cache in front of it (4.2) |
| Config rows of the accounts that requested a config change: the stored config with key hashes, a cancel count and a pending change (read and written by the executor's rules for the transaction kinds) | table `account_configs` (5.1), read from the storage and not cached (4.2) |
| The queue of delayed transfers and its next sequence number (read and written by the executor's rules for the transaction kinds) | tables `delayed_transfers` and `delayed_meta` (5.1), read from the storage and not cached (4.2) |
| Undo records of the current chain's blocks | table `block_undo` (5.1) |
| Pending blocks and the transactions only they need | maps `pending_blocks`, `waiting_on_tx`, `waiting_on_parent`, `listed_by_pending`, `held_for_pending` (memory only) |
| First block received per height | map `first_seen_at_height`, read together with the current chain (4.5 step 6) |
| Invalid blocks | `status` in table `headers` (stored blocks that failed state validation), map `invalid_blocks` (the rest) |
| Requests in flight, what each peer has | maps `in_flight`, `known_inventory` |
| Bans | table `bans` |

### 4.1 Two levels of validation

A block is valid when every rule below holds. The rules split by what they read:

| Rule | Reads | Level |
|---|---|---|
| **Work**: the target is the one the difficulty adjustment prescribes, and the header meets it | ancestor headers | stateless |
| **Commitment**: the Merkle root of the transaction list (each hash with its public keys, item 35) equals the header's `tx_list_commitment`; no hash twice | header + list | stateless |
| **Signer counts**. Each entry has one sender key, one guardian key or one of each. | committed transaction list | stateless |
| **Amount**: every transfer has a positive amount | the block's transactions | stateless |
| **Price**: `base_price` is the value computed from the parent header's base price and gas; every transaction has `price ≥ base_price` | parent header, the block's transactions | stateless |
| **Height**: `height` is the parent header's plus one (item 37) | parent header | stateless |
| **Timestamp**: `timestamp` is greater than the parent header's and at most `MAX_BLOCK_TIMESTAMP`. A timestamp more than `F` ahead of the local clock is not a rule of the block but of when a node accepts it (6.3) | parent header | stateless |
| **Authorization**: every signature of the transaction verifies on the body's hash under its key, in one of the network's signature schemes (verified once, on arrival, 4.4), and the hashes of those keys are signers the sender's config in force accepts for the action (item 30) | account state, the transaction | the signatures stateless; the signers **state** |
| **Release**: the header's `release_commitment` is the root of the final outcomes of the block's release phase (item 30) | account state, the queue of delayed transfers | **state** |
| **Nonce**: each transaction's nonce equals its sender's nonce at that point of the block | account state | **state** |
| **Balance**: each sender's balance at that point covers the transaction's debit: amounts sent in that block + `gas × (base_price + priority_fee)`. A transfer that waits sends none in its block (item 30) | account state | **state** |
| **Gas**: the header's `gas_used` equals the sum of its transactions' gas, each computed in the state the transaction executes against; the total is `≤ block_gas_limit` | account state, the block's transactions | **state** |

- **Stateless validation** needs the block, its transactions and its ancestors' headers. It runs once for every
  block, on every branch, before the block is stored (4.5 step 9).
- **State validation** is the executor applying the block to `accounts` (4.2). It runs **only when the block joins
  the current chain**: when it extends the tip, or when the node switches to its branch (4.6). A block of a side
  branch is stored with its state unchecked.
- **Authorization has two checks.** The node verifies each signature against the public key
  supplied with it and the transaction hash (4.4). This check is independent of account state.
  Execution checks the signing keys against the sender's and any required guardian's definitions
  in force at that transaction's position in the block. A config change can affect this second
  check even when the signatures still verify.
- **Pool rules and block rules.** The pool is stricter than a block:

  | | Pool (admission, 4.4) | Block (this table) |
  |---|---|---|
  | Nonce | the account's nonce at the tip, and one transaction per account | the sender's nonce at that point of the block; an account may have several transactions in a block, with consecutive nonces |
  | Balance | covers the most the transaction can cost: amounts + `gas × price`, with the gas at the tip's state | covers the debit at the block's base price: amounts + `gas × (base_price + priority_fee)`, with the gas at that point of the block |

  In both, the amounts are those the transaction sends in its block: none for a transfer that waits, judged by its wait at the tip in the pool and at its point in a block.

  In a block that can include the transaction, `base_price + priority_fee ≤ price`. Gas and
  eligibility can still change after admission. A watchtower can delay a transfer, an alert can
  expire or a new definition can take effect. The producer executes the selection against the
  candidate block's state and timestamp (6.2). E6 describes pool checks after a tip change.
- **Gas is stateful**: a function of the body and of the state the transaction
  executes against, under the cost schedule in force, computed before the transaction executes. Its parts are
  the authorization (one signature verification per signer the config in force asks for), a fixed
  cost per balance change, the size of the body, and the growth of the state. Two things are read from the
  state: the sender's definition, and whether each recipient has a record, since a transfer that creates one
  pays for it. So the Gas rule is a state rule: it is checked when the block is applied, not when it is stored,
  and a side-branch block is stored with its `gas_used` unchecked.
- **The amount of a transfer is positive** (Amount rule). The reason: an account exists as
  soon as its address receives a transfer or a reward, and whether it exists decides the gas of the
  transfers that pay it. With positive amounts and a positive reward, a record that was created holds a balance,
  and one that spent everything has a nonce above zero, so **a record exists exactly when its balance or its
  nonce is not zero**. The `accounts` table then needs no marker for an account that exists and is empty: no row
  means no record. A zero amount would move nothing and create such an empty record.
- There are no skipped transactions: one transaction failing a state rule makes the whole block invalid.
- An empty block is valid.
- A transaction cannot appear twice on one chain: its nonce is used up the first time. No separate rule is needed.

### 4.2 The executor

The executor is a component of the node, not a separate role. It owns the account state:

- Table `accounts` (5.1): address → `(balance, nonce, alert level, time the alert was raised)`, the state
  **after the current tip**. An address with no row has balance 0, nonce 0 and no alert. The config is not in
  the record (item 29): it is in `account_configs`. Below, a record is written `(balance, nonce)`.
- Table `account_configs` (5.1): address → the account's config row: the stored config, as a
  transaction carries it, with each key as its hash, a cancel count and one pending config change
  (item 31). An address with no row has its initial config (item 28). The executor's rules for the transaction
  kinds read and write it (item 30), and they read it only as the config
  in force at a block's timestamp.
- Tables `delayed_transfers` and `delayed_meta` (5.1): the **queue of delayed transfers**, one row per
  transfer that waits, under the key `(release time, sequence number)`, and the next sequence number to give
  out. The storage reads the queue in key order: the first row at or after a key. The executor's rules for
  the transaction kinds write a row when a transfer comes to wait, and the release phase of a block reads,
  deletes and rewrites rows (item 30); the node runs both for every block it connects
  (`Executor::apply_kinds`, item 34).
- A **cache** of account records in memory, in front of the table. Reads go through it. A block's changes are made in
  it and written to the table when the block is connected or disconnected, in the same write batch that moves the tip
  (E4, E5). So the table always matches `chain_meta.tip`, and a restart loads the state instead of rebuilding it
  (E9).
- Table `watcher_history` (5.1) stores the optional current alert and bounded raises together,
  keyed by watcher address. Storage supports reading, writing and undoing these rows. The current
  executor still uses the expiring alert in the account record.
- Table `block_undo` (5.1): for each block of the current chain, its **undo record**: every state row the block
  wrote, as it was before the block. A state row is a row of `accounts`, `account_configs`,
  `delayed_transfers`, `delayed_meta` or `watcher_history`, key and value together. The record holds one
  entry per row, however many times the block wrote it, in key order: by table in that order, then by key. A
  row that did not exist before the block is held as absent, which for `accounts` is the empty record, for
  `account_configs` no definition, for `delayed_transfers` no transfer, for `delayed_meta` the counter
  at 0 and for `watcher_history` no current alert and no raises.
- There are no per-block state snapshots or state root.

`accounts`, `account_configs`, `delayed_transfers` and `delayed_meta` are the **execution state** the current rules read when a
block is applied. The executor reads them and no other table. Its cache holds account records alone. While a block is applied, the rows it has read and written are held in front of the tip's state, table by table for all four, each row with its value at the tip for the undo record; a transaction that fails takes back what it wrote. The queue is also read in key order there: the first row at or after a key is the lower of the first the block wrote and the first the storage holds that the block has not written, so a row the block deleted is stepped past. A row put in the queue takes the counter's value as its sequence number and moves the counter past it; the counter is the number after the last one given out, so the greatest sequence number a row takes is 2^64 - 2, and a row after it is refused with nothing written. The rules of item 30 call these operations. `block_undo` is node storage, like the blocks and the transactions: the executor writes a block's
record and does not read it. The node reads the record of a block it disconnects and hands it to `revert` (E5).

Operations:

- **`apply_kinds(block, signers)`**, for the block after the tip (items 30 and 34). First the **release
  phase** on the state the parent left, at the block's timestamp; the commitment to its final outcomes must be the
  header's `release_commitment` (6.1). Then each transaction in block order under the rules of item 30, with
  the keys the block's transaction list names for it (item 35), whatever copy the node holds: a copy the
  node verified on arrival (4.4) is the block's only when signed by those keys, and a row that holds the
  body alone (8.7) is executed under them too. The base fee (`gas × base_price`) is
  **burned**: nobody is credited. After the last transaction, the Gas rule on the sum, and `reward_address` is
  credited with the block reward and the priority fees of the block's transactions (6.4). The changes stay
  in the cache until the whole block passed; E4 then writes them, with the block's undo record: the earlier
  value of every state row the block wrote, in key order. A phase or a transaction that fails leaves the
  state unchanged, and the block is reported invalid.
  `block_fields` computes gas, priority fees and the root of final releases. `releases`
  returns each hash and local effect in examination order, including reschedules.
  Both leave storage unchanged.
- **`revert(block, undo record)`**, for the tip block only, with the record the node read from `block_undo`.
  Write back the earlier value of every row in the record; a row whose earlier value is absent is deleted. It
  reads no transaction and no state. The state is then the one after the parent; E5 writes it and deletes the
  undo record.
- **`view(address)`** → the account's record at the tip. Incoming transactions are validated against it (4.4).

What this relies on:

- **A block can be reverted only while its undo record is kept.** The transactions alone are not enough: a
  config change does not hold the row it replaces, and nothing in a block lists what its release phase did. How many blocks back the
  records are kept, and so how deep a reorg the node can follow, is *open* (4.9). On testnet: all of
  them.
- Two nodes hold the same state because they applied the same blocks. Nothing in the protocol lets them compare it;
  a bug in one executor shows up as a disagreement on a block's validity.
- The reward is minted **after** the block's transactions, so a producer cannot spend it in
  the same block.

### 4.3 `TxAnnounce(List[tx_hash])`

An announcement carries transaction hashes and nothing else. The node decides which ones to fetch; nothing about
a transaction is validated here. Its data is validated when it arrives (4.4). One exception needs no fetch: a
transaction the node holds only with a reverted block (in `txs`) or for a pending block (in `held_for_pending`)
was validated when it was first held, and is placed from that data (step 1, E10).

Per `tx_hash`:

1. Held, in `txs` or `held_for_pending` (authorized) or in `waiting` (verified) → ignore, unless it is not in
   `waiting` and is either in `held_for_pending` or in `txs` and in neither the pool nor a block of the current
   chain (held with a reverted block): then place it from the data held, as E1 from step 3, with no fetch and no
   second verification of a signature that verified (E10). Refused for a rule (`Refusal::RuleNotMet`), the
   held copy may be a block's copy signed by keys that are not the account's: the announced copy is then
   fetched, as in step 2 (E1 step 3). One also in `waiting` lost to the pool's transaction
   already; placing it again would change nothing. A `txs` row that holds the body alone is not placed, and
   once no pending block lists it and no block of the current chain includes it, it counts as not held (8.7).
   A pending block that misses a copy of it makes this peer a source of that copy, as in step 2, whatever the
   node holds (4.5 step 1).
2. In `in_flight` → add this peer as a fallback announcer. Otherwise, from an outbound peer, send `GetTxs` to
   this peer (`GetListedTxs` for a copy a pending block misses, 4.5 step 5) and add an `in_flight` entry (E10).
3. Otherwise, from an inbound peer (2.2 step 3): in `delayed_requests` → add this peer to its announcers.
   If not, add an entry there. The new entries of one announcement form a batch, and the node emits
   `DelayTxRequests(batch, inbound_tx_request_delay_millis)`: its clock counts whole seconds, so the transport
   keeps the time and calls the node back when the delay ended. The node then removes the batch's entries and
   handles each transaction, by steps 1 and 2, as if its announcers that are still connected announced it
   then, in the order they did, each as an outbound peer: the first is asked unless the transaction arrived
   or was requested meanwhile, and the others are its fallbacks. An entry is not renewed, so a peer that
   repeats its announcement does not put the request off. With `inbound_tx_request_delay_millis` zero an
   inbound peer is handled as an outbound one.

The node asks what is in memory first: the pool, `held_for_pending`, `waiting` and `in_flight`. A transaction
any of them has is settled with no storage read (one held for a pending block may have a copy in `waiting`
too). Only then is `txs` read: once to learn
whether the transaction is stored, once more for the blocks that include it if it is, and a third time for its
data if no block of the current chain does.

### 4.4 `Txs(List[tx])` (response to `GetTxs` or `GetListedTxs`)

Per transaction (body + authorization). A copy in reply to `GetListedTxs` that is not signed by the keys of
the entry asked for is no reply: it is refused before any of these steps, with no penalty (the peer may be
answering an earlier `GetTxs` for that hash), and the request waits for its reply or its deadline (2.2 step 7).

1. Malformed or over the size limit → protocol violation (4.8).
2. **Never includable** → don't admit or forward; protocol violation (4.8), since an honest node never forwards such a
   transaction: a signature scheme the network does not accept, another network (the node's check), a body invalid on its
   own (`ActionBody::check` rejects a guardian alone signing anything but a recovery, a co-signed
   alert or a nonpositive amount under the Amount
   rule, 4.1), or an empty list of transfers.
3. **A pending block lists this copy** (`listed_by_pending`): its hash with the keys of its signatures
   (`tx_entry`, 2.0) → the block needs the copy whatever the tip's state says of it, so its authorization is
   verified now, as in step 5. Valid → it is **held for validation** whatever happens next, since a
   competing branch may need it (4.6): in `held_for_pending`, by its entry, in memory like the block, unless
   the transaction's `txs` row is that copy (signed by its keys, or of its body alone written with them,
   8.7). Invalid → E2; it is never held. Its keys are not checked against the state: the block executes
   under the keys it lists, which its commitment covers (E4), so a block whose listed keys are not the
   account's fails its state validation on every node alike. A copy signed by other keys than any pending
   block lists, in reply to a request for any copy (`GetTxs`), is no copy of those blocks: it goes on to
   step 4 as any other, and while a pending block misses the transaction, its request moves to the next
   announcer, asked for the block's copy, which it may hold. The decoder checks that the authorization matches
   the body's signer set. A transaction built in memory that fails this check skips the
   state checks and fails authorization in step 5. Execution checks the keys against
   the config in force.
4. **State checks**, against the executor's `view` at the tip. They read a few records and cost little, so they
   come before the authorization, which is not worth verifying on a transaction that cannot execute.
   They are one execution of the transaction at the tip (`Executor::check_action_at_tip`, item 34), in
   execution's order, and its first failure is the refusal:
   - **Nonce.** Below the account's nonce: expired (5.4) → refuse. Above it → refuse: an account has a single live
     transaction; the wallet sends the next one once this nonce is used.
   - **The keys and the signer set** against the configs in force, then **the action's own rules** (a change
     that blocks transfers, the delays, the tip caps) → refuse with the rule (`Refusal::RuleNotMet`).
   - **Gas**, computed at the tip as the action is: it reads whether each recipient has a record (4.1). No
     refusal is of the gas alone: every transaction's is within `block_gas_limit` (item 33).
   - **Balance.** Below the most the transaction can cost, amounts + `gas × price` → refuse. It is not kept: the
     wallet sends it again once the account is funded.
   - **Replacement**, when the pool holds a transaction of this sender (item 34): the new one replaces it if
     its signer set is stronger (guardian, then owner, then both), whatever the prices; if the set is the
     same, only with both `price` and `priority` higher by at least `replace_bump` (*policy*); if it is
     weaker, never. Else → refuse (`Refusal::MarginNotMet`). This is checked here, with the nonce and before
     the authorization.

     The [configurable policy comparison](ACCOUNT_TX_DESIGN.md#configurable-policy-replacement-in-the-pool)
     ranks actions and base delays separately. It shares the existing fee
     arithmetic. The live pool still ranks signer sets.

   A refused transaction's authorization is not verified (unless step 3 did), and nothing is cached about it.
5. **Authorization, then the pool → E1** (section 5.3). Unless step 3 verified it already:
   `(tx_hash, H(authorization bytes))` in `invalid_signatures` → the same failed pair again: invalid without
   verifying. Otherwise verify each signature it carries on the body's hash, under the key it carries it with
   (`Transaction::verify_signatures`, which repeats the stateless judgment of step 3 first). Whether those keys
   are the ones the configs in force ask for is a rule of execution (steps 3 and 4).
   - **Invalid → E2:** cache the pair in `invalid_signatures`, ask the next fallback announcer, and, as the node's
     *policy*, **ban** the peer that sent it (4.8).
   - **Valid →** the node can reuse the signature check. Execution still checks the signing keys (4.1).

   The transaction is now valid on the tip's state → **pool**. The pool holds **one transaction per account: the
   one with the account's next free nonce**. If it already holds one for this sender, the new one passed the
   replacement check of step 4 and replaces it. The replaced one goes to **`waiting`**: it is verified and valid on the
   current state too, so another producer may put it in a block, and then the node already holds it. A
   transaction that skipped step 4 because a pending block lists it (step 3) and does not replace the pool's
   goes to `waiting` as well.
   Pool full, and the transaction does not replace one of the same sender → it enters only if its priority fee in
   the next block (5.2) is above the lowest in the pool and not below `last_evicted_priority_fee`; that
   lowest-paying transaction is then evicted (E7). Otherwise refuse. An evicted transaction is **dropped**, not
   moved to `waiting`: keeping it would hold in memory what was evicted to free memory.

   `price` is not compared with the base price here: the base price changes with every block. A pool transaction
   with `price` below the next block's base price is not eligible for it (6.2) and stays in the pool.
6. **Pending blocks waiting for it** (after step 3): look up `waiting_on_tx[entry]`, the entry of this copy (its
   hash and the public keys that signed it): a block that lists the same body under other keys waits on.
   For each pending block there, remove the transaction from its missing set; a block with nothing missing left goes to step 9 of 4.5. This
   runs whatever the pool would say, and **before** the state checks of step 4: if one of those blocks joins the
   current chain, the transaction is included, and is neither pooled nor announced on its own.
7. **Forward:** `TxAnnounce` to pool peers not known to have it (`known_inventory`). Only a transaction
   admitted to the pool (now, or later from `waiting`, E6): one held only for validation reaches peers through the
   block that lists it (2.5).
8. **Producer:** the pool changed → template rebuild per 6.5.

A refusal in step 4 or by the pool in step 5 is never a violation: the peer may be on another tip.

### 4.5 `BlockAnnounce(header, tx_list)`

Steps in the agreed order (2.5), with the local work.

1. **Known:** in `headers`, `pending_blocks` or `invalid_blocks` → ignore. If the block is pending, the peer is
   another source of its transactions: it is asked for those still missing with no request in flight, and is a
   fallback for those with one. So a block whose first request was given up does not wait to be forgotten.
2. **Unknown parent** (neither in `headers` nor in `pending_blocks`) → don't store, don't forward; fill the gap with
   `GetHeaders` to this peer (section 3). The PoW can't be checked without the ancestors. While the node syncs
   an interval from proofs it sends none: the peer is synced from when that sync ends (8.5, "One at a time").
3. **Parent marked invalid** → the block is invalid too: Ignore, no penalty (the peer may not know).
   **Cheap header checks**, no transaction needed. A failure of any of these → protocol violation (4.8), since an
   honest relayer makes the same checks before forwarding:
   - **size**: `len(tx_list)` is at most what `block_gas_limit` allows at the minimum gas of a transaction;
   - **Work** rule: the target its ancestors prescribe, and the AuxPoW as that target's worth of work on this
     header (6.1). A block is never marked invalid for its AuxPoW: the hash does not cover it (item 23);
   - **base price**: equals the value computed from the parent header (Price rule, first half);
   - **height**: the parent header's plus one (item 37);
   - **timestamp**: greater than the parent header's and at most `MAX_BLOCK_TIMESTAMP` (6.3);
   - **Commitment** rule, including no hash twice. It is the last of these: it hashes the whole list, and none
     of the checks before it reads the entries (the size check takes only their count), so a peer pays for the
     proof of work before the node hashes its list.

   After the commitment and duplicate checks, reject a list with impossible signer counts (2.5).
   Mark this block invalid, with no peer penalty. Interval sync declines the interval before
   requesting its transactions if any entry fails the same check.

   A block that passes them all and is stamped more than `F` ahead of the local clock is dropped here, with no
   penalty and no invalid mark (6.3): being ahead of the clock excuses none of the checks above.
4. **Checks with the transactions the node already holds** (all, some, or none of them): each has
   `price ≥ base_price` and positive amounts. Their gas is not checked here: it depends on the state (4.1). Any failure →
   the block is **invalid**: add to `invalid_blocks`, don't forward, **no penalty** (the relayer may not have held
   that transaction).
5. **Missing transactions**: those of which no copy signed by the keys the list names is in `txs`,
   `held_for_pending` or `waiting` (one in `waiting` is verified and counts as held; a `txs` row of the body
   alone counts when it was written with those keys, 8.7). A copy signed by other keys is not the block's.
   → send `GetListedTxs` with their entries to the announcer and don't wait. `NotFound` → while pending
   blocks list the transaction under other keys too and miss the copy of another entry, ask the same peer for
   that entry, one entry it has not declined at a time (a request remembers the entries its peer declined);
   then ask another peer that announced the same block. A hash a reply names twice in its `NotFound` counts
   once. An invalid authorization in the reply → E2; the block stays pending
   until a valid authorization of that transaction arrives.
   - **Asking again** (*policy*). While an announced block lacks transactions, the node asks
     its announcers for them again each time `request_timeout_secs` have passed since the block arrived or
     since it last asked this way: the earliest announcer still connected, with the later ones as fallbacks.
     A transaction with a request in flight is not asked for twice: the announcers become its fallbacks.
     This goes on until the block validates or is forgotten (step 8). A peer's later announcement of the
     block (step 1) does not restart the count: a peer that repeats its announcement would otherwise keep
     the others from being asked.
   - Why: a peer forwards a block before it holds the transactions (step 6) and answers `NotFound` until it has
     fetched them. It never says when it has: it announces a transaction when it pools it, and the one that
     completes the block there joins the chain with it instead. A node whose other peers announce the block
     asks them (step 1). A node with one peer, or whose peers all forwarded early, would have nobody left to
     ask: the block and every block on it would stay pending until forgotten, and a header sync would then
     bring them. A node whose only peer keeps no pool, and so holds none of a block's transactions when it
     forwards it, would follow the chain in steps of six block intervals.
   - A block that came by a header sync is not asked for this way: its sync asks for it, within its window
     (3.5 step 4).
   - One tick asks again for at most `max_sync_txs_per_pass` transactions, the lowest block first and the first
     block whole, so that a chain of pending blocks does not fill the peer's send queue (2, "One message for
     many hashes"); the blocks left are asked for at the next tick.
   - What this adds to what peers can make the node send: for each announced pending block, one round of
     requests per `request_timeout_secs`, to that block's announcers only. A peer is the first announcer of at
     most `max_pending_blocks_per_peer` pending blocks, and each of them carries a proof of work. The round
     is not a bound on a peer's own doing: a peer that announces a pending block again is asked at once,
     every time, for the missing transactions that have no request in flight, and becomes a fallback for the
     rest (step 1). That is before any check of the header and whoever announced the block first.
6. **Forward to pool peers now** (except the peer it came from and peers known to have it), **only if** it is the first
   block received at its height: `first_seen_at_height[height]` is empty and the current chain has no block at that
   height → set it and forward. Not first → don't forward now; forward later only when it joins
   the current chain (2.5 step 7). The current chain is asked as well because the map is memory only and is filled by announcements: after
   a restart, or for a block that came by header sync, it has no entry though the node holds a block at that height.
7. **Pending** when stateless validation can't finish yet: a transaction is missing, or the parent is pending. Put it
   in `pending_blocks` (header, transaction list, missing set, announcers, `first_received`, and when its
   transactions were last asked for, step 5), and register it in
   `waiting_on_tx` (per missing transaction), `waiting_on_parent` (if the parent is pending) and `listed_by_pending`
   (every transaction it lists). A pending block is **never rejected**. Transactions fetched for it are held
   for its validation and enter the pool only if the pool rules admit them. A transaction it lists that the node holds only in `waiting` is copied to
   `held_for_pending` now, so that it outlives `waiting_ttl` while the block
   is pending. Nothing is written: such a transaction is kept with the block, and the block is in
   memory (the principle opening 5.1).
8. **Forgetting a pending block**: on each new
   tip and on a timer, drop every `pending_blocks` entry whose `first_received` is more than `N` block intervals ago
   (`N` *open*, 4.9), and unregister it from the `waiting_on_*` maps and `listed_by_pending`. A transaction it alone
   held (in `held_for_pending`, listed by no other pending block) leaves that map and is offered to the pool once
   (E1 from step 3); refused, it is dropped. The block was never on disk, and that transaction is no longer: it
   was either only ever in memory, or it left `txs` when it left the pool (E6, E7). Nothing is penalized. If the
   block comes back, it is handled as new.
   *Policy:* when `held_for_pending` holds more than `max_held_bytes` (4.9), pending blocks are forgotten the
   same way, with their descendants, until it fits: the deepest first, a block's depth being how many pending
   blocks lie between it and a stored block; among blocks as deep, the one first received earliest; then the
   lowest hash. Only blocks that list a held transaction are forgotten, alone or shared with others, which a
   block's own list shows at the cost of its length. That can be sooner than `N` block intervals (item 25); it bounds the memory peers can make the node use.
   - Why this order: a block whose parent is stored validates as soon as its transactions arrive, and one deeper
     waits on every pending block below it. Near the tip, every candidate's parent is stored, so a block that has
     waited longest, likely stale, goes before a new tip candidate.
   - Why only blocks that list held bytes: one that holds nothing would go without bringing the map down.
     Shared bytes count for every block that lists them, so a peer that makes its blocks share their bytes
     gains no shelter by it.
   - A header sync's blocks are forgotten like any other: the cap is a bound with no exception. A sync that
     loses one ends when a transaction list it asked for finds the parent gone (3.5 step 4), and the peer's next
     announcement starts another. Syncs fetch up to `max_blocks_in_flight_per_peer` blocks each at once, so the
     cap should fit what the expected number of syncing peers fetch, or their syncs lose their far ends.
   - It always ends within the cap: every held transaction is listed by a pending block the sweep may forget.
     Placing what a forgotten block released can evict a pool transaction that another pending block lists into
     `held_for_pending`, after the order was read: the sweep reads the order again until the map fits.
   - The node checks once it has handled each message, tick, local submission and own block (the steps that can
     hold more), so between checks the map can pass the cap by what one of those brings.
9. **Stateless validation completes**, once nothing is missing: all transactions held, in `txs`,
   `held_for_pending` or `waiting` (so every one was authorized on arrival; none
   is verified again), parent stored. Check the Amount
   rule and the second half of the Price rule over the whole block. The Gas rule waits for state validation.
   - **Passed → E3:** the block is written to disk with its total work, and with its transactions in
     `held_for_pending`; remove it from `pending_blocks` and `listed_by_pending`, and those transactions from
     `held_for_pending` (they are kept by `tx_blocks` from here on); release
     `waiting_on_parent[block_hash]` (its children try this step in turn); go to step 10.
   - **Failed →** `invalid_blocks`; drop it and its pending descendants, releasing their held transactions as in
     step 8; **no penalty** for the relayer.
10. **Fork choice and state validation**. The node follows the chain with the **most total work** among the
    stored chains that hold no block marked invalid: the sum, over its blocks, of the work each block's target
    represents, not the block count. Ties: stay on the current chain (after a switch that failed part of the way,
    the chain the node was on before it, 4.6 step 4). The tip is the best stored block whenever fork choice ends,
    so the block just stored is the only one that can beat it, and the two are compared without a search of the
    stored blocks. If a block of its branch then fails during the switch, the answer of 4.6 step 4 is known
    without a search as well: the chain the node was on. Nothing else stored had more work, the failed block
    takes the block just stored with it, and a tie goes to the chain the node was on. The stored blocks are
    searched only at startup (E9), when the tip is not yet known to be the best: a stop
    between storing a block and connecting it leaves a better one behind. For
    the block just stored:
    - **It extends the tip** → state validation: `apply` (4.2). Valid → E4; forward it (2.5 step 7: to non-pool
      peers, and to pool peers too if it was not forwarded in step 6). Invalid →
      E8: mark it invalid; the tip does not move.
    - **Its branch now has more work than the current chain** → switch to it (4.6).
    - **Otherwise** → it stays a stored side-branch block. Its nonces and balances are **not checked** now, and it is
      not forwarded to non-pool peers.
11. **New tip** → E6 (pool) and a template rebuild (6.5). Mine only on the tip, which is always fully
    validated.

**What is checked before forwarding:**

| Requirement | Before forwarding to pool peers | Before forwarding to non-pool peers |
|---|---|---|
| Parent known | yes (stored or pending) | yes (on the current chain) |
| Work and Commitment rules, size, base price | yes | yes |
| First block received at its height, with no block of the current chain there (else only when it joins the current chain, 2.5 step 7) | yes | yes |
| Price and Amount rules on the transactions already held | yes | (part of stateless validation) |
| All transactions held, each authorized (its signature verified, or a row that holds the body alone, 8.7) | **no** | yes |
| Price and Amount rules over the whole block | **no** | yes |
| Nonce, Balance and Gas rules (the block was applied to the state) | **no** | yes |

### 4.6 Switching to a fork

A stored side branch reaches more total work than the current chain (4.5 step 10). Its blocks passed stateless
validation; their nonces and balances have not been looked at. With `F` the last common block:

1. Stop mining.
2. **Revert** the current chain's blocks from the tip down to the one after `F`, newest first: `revert` (4.2) and E5
   for each. `accounts` is now the state after `F`.
3. **Apply** the branch's blocks from the one after `F` up to its tip, oldest first: `apply` and E4 for each. This is
   their state validation.
4. **A block `X` fails** `apply` → E8: mark `X` and every stored descendant invalid. `accounts` is the state after
   `X`'s parent. **Run fork choice again over all stored chains** that hold no invalid block: the best one may be
   the applied part of the branch (stay there), the old chain, or a third branch. A tie goes to the old chain, not
   to where the failed switch left the node: the node stood on the old chain first, and only strictly more work
   moves it. If it is not where the node
   stands, move to it with this same procedure, from step 2 (revert to the common block, apply the rest; the old
   chain's blocks were valid on this state before, so they are valid again). A failure there repeats this step.
   It ends: every round marks at least one block invalid. In practice the answer is the old chain, known without
   looking at the stored chains, whenever the tip was the best stored block before the switch (4.5 step 10); the
   other outcomes can arise only during startup fork choice (E9).
5. E6 once for the whole switch (returning transactions, pool revalidation, template). Announce the new tip's blocks
   as in 2.5 step 7: to all peers if not forwarded before, otherwise to non-pool peers.

Notes:

- The cost is one `revert` or `apply` per block on the two sides of the fork. No signature is verified:
  every stored block's transactions were authorized when they arrived, and the verdict is kept.
- A branch that fails state validation costs the node one round of reverts and applies, once (the mark keeps it from
  being tried again), and costs its author more proof of work than the honest chain has since `F`.
- This is the order Bitcoin Core's `ActivateBestChain` uses: disconnect to the fork point, connect the new branch,
  and on a failure mark the block invalid and pick the best remaining chain.

### 4.7 Serving `GetTxs`, `GetListedTxs`, `GetBlockTxHashes`, `GetHeaders`

`GetTxs`: every transaction the node holds with its signature verified, from table `txs`, from
`held_for_pending` or from `waiting`; anything else, a `txs` row that holds the body alone included, →
`NotFound` (2.3). `GetListedTxs`: the same, of the copy each entry names alone (2.3). `GetBlockTxHashes`: from
`block_txs` and `pending_blocks` (2.4). `GetHeaders` / `Headers`: section 3. `GetBodies`: 8.7. Own block found:
section 6.5.

### 4.8 Protocol violations and penalties

The actions:

- **Ignore:** drop the message; nothing else.
- **Disconnect:** close the TCP connection to the peer and free its slot. Don't dial it again for a
  `reconnect_backoff` (*policy*); it may connect in again later, within the inbound cap. No record is kept beyond that.
- **Ban** (only for an invalid authorization; the **peer** that sent it, not the transaction's sender). It is the
  node's policy, not a protocol rule: once definitions can change, a peer on
  another fork may have verified the transaction under another definition of the account. Write
  `bans[IP] = now` (the ban time) and ban the IP in discv5,
  disconnect, refuse its inbound connections and don't dial it until `ban time + ban_duration` (from the config).

| Event | Action | Source |
|---|---|---|
| Invalid authorization, on a transaction that passed the state checks or that a pending block lists | **Ban** | *policy* |
| Header failing PoW or its target, or carrying the wrong base price or height | Disconnect | *policy* (open: or a misbehavior counter) |
| Transaction list not matching the commitment, repeating a hash, or over the size bound | Disconnect | *policy* |
| Malformed or oversized message; wrong network or no common version | Disconnect | *policy* |
| No `Headers` or `BlockTxHashes` reply within `request_timeout` of the request | Disconnect | *policy* (3.7) |
| Transaction with an amount that is not positive | Disconnect | *policy* |
| Transaction not valid on our state (expired, a nonce ahead, balance not covered), not replacing, or pool full | Ignore: no penalty | the peer may be on another tip |
| Block failing the Price or Amount rule on its transactions, or a state rule (Gas included) | Ignore: no penalty | the peer may have relayed it before validating (4.5) |
| Block with an unknown parent | Ignore, and `GetHeaders` | section 3 |
| Timestamp more than `F` ahead of the local clock | Ignore, never penalize | 6.3 |
| A body in `Bodies` not asked for | Ignore | 8.7 |
| `ProvenRanges` not asked for | Ignore | 8.5 |

### 4.9 Open questions from this section

- `N`: how many block intervals before a pending block is forgotten; a cap on pending blocks per peer.
- **The `waiting` cache.** The value of `waiting_ttl` (short: a few block intervals) and its size limit. It is
  memory only, so a transaction dropped from it is simply sent again by its wallet.
- **Spam.** A transaction enters the pool only if its sender can pay for it on the current state, as in Bitcoin
  (inputs must exist), and a sender has one pool transaction at a time. A second one with the same nonce that
  would not replace it is refused before its authorization (4.4 step 4). What is left is the `waiting`
  cache, which is bounded, and the cost of verifying signatures of transactions that are then refused (an
  invalid authorization, a full pool): per-peer rate limits.
- **Undo depth**. How many blocks back the node keeps undo records (`block_undo`, 4.2), and so how
  deep a reorg it can follow; and what it does on a reorg deeper than that. On testnet every record is kept.
- **Pool revalidation.** E6 revisits transactions from touched accounts and returning senders.
  After a disconnect it also revisits every pool and waiting sender. On a forward step, should
  a change to a guardian or watchtower trigger a check of every account that names it?
- **The signature scheme** (to change later). The schemes a network accepts are a config value, a set
  of one or more of SLH-DSA over BLAKE2s or over SHA-2, each at the 128s and 128f parameters.
  SLH-BLAKE2s-128s is the one the authorization proofs verify and the devnet runs by default; the proofs
  verify none of the others yet. A transaction with a signature under a scheme outside the set is never
  includable (4.4, step 2). An account's keys may be of any scheme of the set, so one network holds
  accounts of different schemes, and an account that adds a key of another scheme holds keys of several.
  All four rest on a hash function alone. Their tags in the encoding are 1 (SLH-DSA-SHA2-128s),
  2 (SLH-BLAKE2s-128s), 3 (SLH-BLAKE2s-128f) and 4 (SLH-DSA-SHA2-128f). Tag 0 is no scheme's, and bytes
  that carry it do not decode. Which of them the network keeps is open.
  The ledger and peer protocol share one set of enabled schemes. For a
  [logical key](ACCOUNT_TX_DESIGN.md#logical-keys), the ledger selects the first
  safe enabled slot, falling back to the first enabled slot when all are unsafe.
  Each key contributes at most one signature. This rule is for the new account
  policy and leaves the live transaction format unchanged.
- `replace_bump`, and whether replacement is wanted at all.
- `reconnect_backoff` after a disconnect; disconnect vs a misbehavior counter for the *policy* rows of 4.8.
- Transactions held for validation are memory a peer can make the node use: at most the pending cap per peer × the
  transactions of a full block, for `N` block intervals, and at most `max_held_bytes` over all peers once each step
  is handled (*policy*, 4.5 step 8). Each pending block passed its PoW check before its transactions were
  requested, so the space costs the peer work. Reaching `max_held_bytes` forgets the deepest
  pending blocks first, then the oldest, a header sync's too (4.5 step 8, 3.5 step 4); the devnet's value is
  256 MiB, room for three peers syncing at once 16 full blocks of about 4.5 MB each, and the announced pending
  blocks besides. Bounding what syncs fetch by a share of the cap, so that the cap never needs to forget their
  blocks, is left to a later change. Chains of pending
  blocks a peer stacks on its own go first. Among blocks on stored parents the oldest goes first, and that a peer
  can game: a forgotten block is not marked invalid, so a peer can announce its own blocks again to keep them
  newer, and time the crossing of the cap with one `Txs` reply, so older honest blocks go first. Such blocks
  rarely hold memory: an honest tip candidate's transactions are almost always in the pool already. And the
  sweep does not charge held bytes to the peer that brought them: a peer that fills the cap within its pending
  limits, with blocks listing fresh transactions it alone has, can make the sweep forget other peers' pending
  blocks, a sync's included. What bounds that peer is the per-peer pending cap and the work each block
  costs. Charging the held bytes to the first announcer and forgetting the blocks of
  the peer holding the most is the stronger rule; *open*. Pending blocks keep living `N` block intervals,
  not one round trip followed by a request for the whole block as in Bitcoin Core; to revisit if the cap binds in
  practice.

---

## 5. Transaction pool and storage

How a node stores transactions and blocks, what it keeps in memory, and how each event updates both.

Principles:

- **Disk is authoritative, memory is a cache.** Blocks, transactions and the account state at the tip are on disk.
  Every in-memory map is a cache of a table, is rebuilt from the tables, or is short-lived, so losing it costs time,
  not correctness.
- **The pool holds the transactions that are valid on the tip's state**: verified, nonce equal to the account's
  nonce, balance covered; at most one per sender. They are the only candidates for the block the node builds.
  A transaction leaves the pool when a block including it joins the current chain, and is offered back if that
  block leaves it.
- **A verified transaction that is not the pool's choice is cached, not pooled** (`waiting`): the one a
  replacement pushed out of the pool, and one the node verified for another reason (a pending block lists it, or
  it came back from a reverted block) that does not replace the pool's. Another producer may include it.
  Such transactions are never put
  in the node's own block, are checked again when the tip changes, and live for a short time (`waiting_ttl`). A
  transaction whose nonce is ahead or whose balance is not covered is not kept at all, and neither is one that
  arrives with the nonce of the pool's transaction and would not replace it: it is refused before its
  authorization (4.4 step 4).
- **A transaction listed by a stored or pending block is kept, whatever the pool thinks of it.** Pool rules judge
  the current chain's state and decide what the node mines, never what it can validate: a competing branch spends
  the same nonces differently, and the node must still be able to switch to it.

### 5.1 DB tables (on disk)

A key-value store with one table (column family) per row below. Writes of one event go in a single atomic write batch.

**Principle: no data of a pending block is written to disk.** Neither the block nor a
transaction that only pending blocks need reaches a table; both live in memory (`pending_blocks`,
`held_for_pending`, 5.2) and reach the disk only when the block passes stateless validation (E3) or the
transaction enters the pool (E1). A restart forgets every pending block, so anything written for one would
outlive its reason and need a scan of the table to find again. So every row on disk has a reason that survives
a restart: a `txs` row is in `pool_members` or in `tx_blocks`. A change that writes for a pending block breaks
this and needs a new decision.

| Table | Key → value | Contents | Written on |
|---|---|---|---|
| `txs` | `tx_hash` → body + authorization, or the body alone (8.7) | Every **authorized** transaction that is in the pool or included in a stored block. One that only pending blocks need is held in memory instead (`held_for_pending`, 5.2), so a restart has nothing to clean up. A row may instead hold the body alone, with no authorization and no signature verified, marked with a block hash: a sync of an interval from proofs writes one for a covered transaction the node holds no copy of signed by the keys its block lists, in place of any row of other keys, and replacing signatures writes one for each covered transaction (8.5, 8.7). On disk the rows without an authorization are a table of their own, `tx_bodies`. Presence with an authorization means "a valid signature of this body is known". | E1, E3 (added; each also puts a verified copy signed by the row's keys in place of a row that holds the body alone), E4, E6, E7, E9 (deleted) |
| `proven_signers` | `tx_hash` → `(List[owner key hash], List[guardian key hash])` | For each `txs` row that holds the body alone (8.7), the keys its block's transaction list names for it, which its record covers (item 35): they say which block's copy the row stands for, since a block runs under the keys its list names, and a reorg can put that body in a block that comes with no record. On disk: the number of the owner's keys in one byte and their hashes, then the same for the guardian's. Written in the same write as the body alone, and deleted with it or when a verified copy takes its place: a copy signed by those keys, or any copy the pool takes, which takes the row whatever its keys. | With the body alone (8.5, 8.7); deleted with the row (E4, E6, E7, E9), when a verified copy signed by its keys replaces it (E1, E3, 8.5), or when the pool takes any copy (E1) |
| `pool_members` | `tx_hash` → `first_seen` | The pool's transactions, to rebuild the pool after a restart. | E1, E4, E6, E7 |
| `headers` | `block_hash` → `(header, height, total_work, status)` | Every block that passed stateless validation, current chain and side chains. `status`: stored, or failed state validation. | E3, E8 |
| `aux_pows` | `block_hash` → `aux_pow` | The AuxPoW each stored block arrived with, in its one encoding (6.1), for relaying the block and serving its header. Genesis has none. | E3 |
| `block_txs` | `block_hash` → `List[tx_entry]` | The ordered transaction list of each stored block (the block body, minus the payloads in `txs`): each hash with the public keys of the block's copy (item 35), so the commitment can be recomputed and served once the signatures are gone. | E3 |
| `tx_blocks` | `tx_hash` → set of `(block_hash, position)` | Reverse index of `block_txs` with the zero-based `u32` position on each fork. | E3 |
| `main_chain` | `height` → `block_hash` | The current chain. | E4, E5 |
| `chain_meta` | key → value | `tip` (hash, height, total work). `latest_chain_proof`: the node's latest chain proof (8.4). | E4, E5; the chain proof when the proven chain changes (8.4 to 8.6) |
| `accounts` | address → `(balance, nonce, alert level, time the alert was raised)` | The account state after `chain_meta.tip`. Changed only together with the tip, in the same write batch. No row = no record: balance 0, nonce 0, no alert (4.1). On disk: 33 bytes, the balance, the nonce, the level as one byte and the time as a `u64`, which is 0 in every row until a rule writes it. | E4, E5 |
| `account_configs` | address → `((List[key hash], threshold, transfer delay, owner delay, recovery delay or never, List[watchtower], guardian or none), cancel count, pending change or none)` | The config row of an account that requested a config change (4.2, item 31). First the definition, as stored after folding due changes, with each key as its hash: 1 to 8 key hashes, the number of them that sign (1 to their number), the three delays in seconds (the transfer delay at most the owner delay, the owner delay at most 365 days, the recovery delay never or from the owner delay to 365 days, and never when there is no guardian; the network's bounds on the three delays, item 30, are parameters and no bound of the row: the shortest transfer delay, which holds only an account with a guardian, and the longest transfer, owner and recovery delays), at most 8 watchtower addresses and at most one guardian address. On disk: a `u32` count and the key hashes, the threshold as one byte, the transfer delay and the owner delay as a `u64` each, the recovery delay as one byte that is 0 for never or 1 followed by a `u64`, a `u32` count and the watchtowers, then one byte that is 0 for no guardian or 1 followed by its address: 27 bytes, 8 more with a recovery delay, and 32 per key hash or address, so 155 for two of three keys with one watchtower, and at most 579. Each list is sorted with no entry twice, and a row that breaks a bound or the order does not decode. Then the cancel count as a `u64`, and one byte that is 0 for no pending change or 1 followed by it: the change as stored after folding due changes, the signer set as one byte (0 the owner, 1 the owner and the guardian, 2 the guardian) and the time of the request as a `u64`. The executor's rules for the transaction kinds write them (item 30) when the node connects a block (`Executor::apply_kinds`), and read the row only as the config in force at a block's timestamp (item 31). No row = the account has never requested a config change, and has its initial config (item 28). State after `chain_meta.tip`, changed only together with the tip. | E4, E5 |
| `delayed_transfers` | `(release time, sequence number)` → `(tx hash, sender, requested at, cancel count, records paid for, List[transfer])` | The queue of delayed transfers (4.2), written when a transfer comes to wait and read, deleted and rewritten by the release phase of a block (item 30), both when the node connects a block (`Executor::apply_kinds`). The key is 16 bytes, the release time then the sequence number, each a big-endian `u64`, so the order of the table is the order of the queue: by release time, then by the order the transfers were queued in. The row: the hash of the transaction that requested the transfer, its sender, the timestamp of the block that included the request and the sender's cancel count at the request as `u64`s, the number of recipient records the request paid to create in one byte, then the transfers as a transaction carries them (130 bytes for one recipient). More records paid for than transfers does not decode. Read in key order: the first row at or after a key. State after `chain_meta.tip`, changed only together with the tip. | E4, E5 |
| `delayed_meta` | `"next_sequence_number"` → `u64` | The sequence number the next queued transfer takes (4.2), the one row of the table. No row = 0, where the counter starts. State after `chain_meta.tip`, changed only together with the tip. | E4, E5 |
| `watcher_history` | watcher address → `WatcherState` | The current alert, if any, and up to 175 retained raises. Clearing the alert leaves the raises intact. See [Watcher history](ACCOUNT_TX_DESIGN.md#watcher-history) for the encoding. Live alert execution still uses the account record. | E4, E5 |
| `block_undo` | `block_hash` → `List[(state table, key, value before the block or absent)]`, in key order, one entry per row | The undo record of each block of the current chain (4.2): the state rows the block wrote, each as it was before the block. The state tables are `accounts`, `account_configs`, `delayed_transfers`, `delayed_meta` and `watcher_history`, so a key is an address, the 16 bytes of a queued transfer's key, or nothing for the one row of `delayed_meta`. On disk: a `u32` count, then per entry the table's tag byte (0 for `accounts`, 1 for `account_configs`, 2 for `delayed_transfers`, 3 for `delayed_meta`, 4 for `watcher_history`), the key, and a byte that is 0 for a row that was absent or 1 followed by the length-prefixed row, which for `delayed_meta` is the counter as 8 little-endian bytes. An unknown tag, entries out of key order, a repeated entry and an entry marked as a row that existed whose value is the one an absent row reads as (an empty account, a zero counter or an empty watcher row) do not decode. Written when the block is connected, deleted when it is disconnected; a side-chain block has none. How far back they are kept: *open* (4.9). | E4, E5 |
| `block_signer_keys` | `block_hash` → `List[(owner bits, custody bits)]`, in block order | The keys that signed each transaction of a block of the current chain, as bits under the configs in force at the transaction's point in the block (8.2, 8.3, item 34): what a prover makes the block's records of, and what a listed record is checked against. On disk: a `u32` count, then two bytes a transaction. Written when the block is connected, deleted when it is disconnected, with the undo record; genesis, which holds no transaction, has none. | E4, E5 |
| `block_releases` | `block_hash` → `List[(tx_hash, effect, release time if rescheduled)]` | Each row examined in order, including reschedules. The local row holds a `u32` count, then each 32-byte hash and its effect (0 released, 1 rescheduled, 2 dropped as canceled, 3 dropped for insufficient funds). A reschedule adds its new `u64` deadline. The queue holds the sender only while the transfer waits. Write on connect and delete on disconnect with the undo record for each canonical block above genesis. | E4, E5 |
| `transfer_status` | `(tx_hash, block_hash)` → `requested(release time)` or `examined(effect, release time if rescheduled)` | The status index (`ACCOUNT_TX_DESIGN.md`, 4.4): what each block of the current chain did with the delayed transfer `tx_hash` requested. The request entry holds only the initial release time. Each examination records its effect. Reading entries by canonical height gives the latest schedule and any final outcome. A cancellation appears here only when the release phase drops the transfer. A local table, not state. On disk the key is the transaction's hash then the block's hash, so that one transfer's entries are one range. Written when the block is connected, deleted when it is disconnected, with the undo record: the revert deletes the entry of each of the block's transactions and of each transfer its `block_releases` row names, and a hash the block has none for deletes nothing. Every block of the current chain above genesis has its entries. | E4, E5 |
| `bans` | IP → `banned_at` | Bans for invalid signatures. The ban ends at `banned_at + ban_duration`, with `ban_duration` from the config, so a config change applies to existing bans too. | E2 |
| `proven_ranges` | `after` (block hash) → `(last, last_height, num_entries, digest or none)` | Fast sync (8.4): each range of the proven chain, keyed by the block before it. Ranges chain from genesis. | when the proven chain changes (8.4 to 8.6) |
| `block_records` | `block_hash` → `List[record]`, in block order | Fast sync (8.2): which keys signed each transaction of a block of a proven range. | when the proven chain changes (8.4 to 8.6) |
| `checkpoints` | `last_height` → `(format, last, output, proof bytes)` | Fast sync (8.4): every chain proof that is kept, by the height it ends at. They end on the current chain, so a height names one. | when the proven chain changes (8.4 to 8.6) |

Each block write, including during fast sync, indexes positions in the same
batch as its transaction list. Status reads select the pair on the current
chain without loading the list. On a reorganization the canonical choice
can change without rewriting the index.

- **Deleting a transaction's data** (E4, E6, E7, E9): `txs[tx_hash]` is deleted when it leaves the pool and no stored
  block references it (`tx_blocks`). If a pending block lists it (`listed_by_pending`), it moves to
  `held_for_pending` in the same step. So every row of `txs` is in `pool_members` or in `tx_blocks`, after a crash
  as well.
- **A reorg** (E6): a transaction from a block that left the chain is offered to the pool only if no block of the new
  current chain includes it.

The discv5 node table is kept by the discovery crate (section 1).

Full history on testnet: a transaction included in a block of the current chain is never deleted. Side-chain
retention is *open*: when side-chain blocks are deleted, transactions only they reference are deleted with them.

### 5.2 In-memory maps (caches)

**The state** (the executor, 4.2):

| Map | Key → value | Rebuilt from | Bound |
|---|---|---|---|
| account cache | address → the account's record at the current tip | table `accounts`, on demand | *policy:* the whole state while it fits, else an LRU |

**Managing the data** (transactions, blocks, peers):

| Map | Key → value | Rebuilt from | Bound |
|---|---|---|---|
| `pool` | `tx_hash` → `PoolEntry` (below) | `pool_members` + `txs` | pool limits (bytes, count, per sender: *policy*) |
| `by_sender` | sender → its pool transaction (one) | `pool` | same as `pool` |
| `by_priority_fee` | `(priority fee in the next block, tx_hash)` (ordered set): read highest first for selection, lowest first for eviction. The fee is `min(priority, price − base_price)` at the next block's base price; a transaction with `price` below it is not eligible, would pay nothing and is last. Built again when the tip changes (E6) | `pool` | same as `pool` |
| `last_evicted_priority_fee` | the priority fee, in the next block, of the transaction most recently evicted for lack of room. The node keeps that transaction's `price` and `priority`, so the fee follows the base price as the fees in `by_priority_fee` do | none: empty on restart | — |
| `returning` | `{tx_hash}` of blocks disconnected during a reorg, waiting for the reorg to finish | nothing | one reorg |
| `touched` | `{address}`: accounts a just-applied or just-reverted block changed (senders, recipients, reward address), waiting for E6 | nothing | one tip change |
| `waiting` | sender → nonce → **set** of its verified transactions that are valid on the current state but not in the pool: same-nonce transactions that are not the pool's (several may share a nonce: one replaced in the pool, and one verified for a pending block or returned by a reorg that did not replace it) (4.4 step 5) | nothing (memory only; lost on restart) | `waiting_ttl` (short), and a size limit: values *open* (4.9) |
| `invalid_signatures` | `(tx_hash, H(authorization bytes))` → `()` | nothing (pure cache) | LRU, size *policy* |
| `pending_blocks` | `block_hash` → (header, transaction list, missing transactions, announcers, `first_received`) | nothing (memory only) | forgotten after `N` block intervals; cap per peer (4.9) |
| `waiting_on_tx` | `tx_entry` → {pending `block_hash`}: the blocks that miss the copy of that entry | `pending_blocks` | with `pending_blocks` |
| `waiting_on_parent` | pending parent `block_hash` → {child `block_hash`} | `pending_blocks` | with `pending_blocks` |
| `listed_by_pending` | `tx_hash` → {pending `block_hash` → `tx_entry`}: every transaction a pending block lists, missing or held, with the keys each block lists it with | `pending_blocks` | with `pending_blocks` |
| `held_for_pending` | `tx_entry` → body + authorization: the authorized copies a pending block lists that `txs` does not hold, by the keys of their signatures (4.4 step 3, 4.5 step 7) | nothing (memory only; lost on restart with the blocks) | until the pool or a stored block takes it (E1, E3), or no pending block lists it (4.5 step 8); at most `max_held_bytes` once each step is handled (4.5 step 8, 4.9) |
| `invalid_blocks` | `block_hash` → `()`: blocks that failed stateless validation (never stored) | nothing (pure cache) | LRU, size *policy* |
| `first_seen_at_height` | height → first block hash received there by announcement, or mined here; a height the current chain has reached counts as taken without an entry (4.5 step 6) | nothing | heights near the tip |
| `in_flight` | `tx_hash` → (asked peer, fallback announcers, deadline, the entry asked for or any copy, the entries the asked peer declined) | nothing | request timeout |
| `delayed_requests` | `tx_hash` → inbound announcers not asked yet, first announcer first, by batch (4.3 step 3) | nothing | `inbound_tx_request_delay_millis` after the first of them announced |
| `known_inventory` | peer → recent transaction/block hashes it has or was sent | nothing | small LRU per peer |

**Producing the next block** (section 6):

| Map | Key → value | Rebuilt from | Bound |
|---|---|---|---|
| `template` | the next block: an ordered `List[tx_entry]` of transactions chosen from `pool`, each with the keys of its pool copy (6.2; this order is what the Merkle root commits to, 6.1), plus the header fields | `pool`, tip | replaced on every rebuild (6.5) |

The invalid verdict is keyed by the **pair** `(tx_hash, H(authorization bytes))`. The hash excludes the signature, so
keying by the hash alone would block a later valid signature of the same body; the pair blocks only the exact
combination that failed.

**`last_evicted_priority_fee`.** When the pool is full, the node evicts the last transaction of
`by_priority_fee`, the one that would pay a producer least in the next block (E7). Its priority fee is kept, and
while the pool is full, a new transaction that would pay less is refused. *Policy:* cleared when the pool drops below its limit again, and on restart.

`PoolEntry`:

| Field | Value |
|---|---|
| `sender`, `nonce` | from the body |
| `gas` | at the tip's state, under the cost schedule in force; computed again when the transaction is placed again (E6) |
| `price` | from the body; the transaction fits a block iff `base_price ≤ price` |
| `priority` | from the body; with `price` and the next block's base price it gives the pool's order |
| `size_bytes` | body + authorization |
| `first_seen` | local time |
| `announced_by` | set of peers |

**Why any set of pool transactions makes a valid block.** Each pool transaction is valid on the tip's state by
itself, and the pool has one per sender. Inside a block, an account's balance goes down only through its own
transaction; everything else (receipts, the reward) only adds, and its nonce is moved by nobody else. Its gas
inside the block is at most its gas at the tip: a record that exists at the tip still exists at every point of
the block, since executing never removes one. So whichever pool transactions the producer picks, in whatever
order, each still passes Nonce and Balance, and their gas at the tip bounds the block's. The header's `gas_used`
itself must be exact, and two transactions that pay the same new address do not both create it, so the producer
executes the selection in order to get it (6.2). A block of another producer may hold several
transactions of one account (4.1); the node's own never does.

### 5.3 Events and updates

**E1. A transaction arrives and its signature verifies** (4.4). A transaction already held gets here when it is offered
to the pool again (4.5 step 8, E6, a local submission, or an announcement of one held only with a reverted or
pending block, E10): it starts at step 3, with no signature verified again.

1. `in_flight`, once steps 2 and 3 are done: remove the entry; while a pending block misses a copy signed by
   other keys than this one's, ask the next fallback announcer instead (4.4 step 3).
2. **Held for validation:** a pending block lists this copy's entry and the transaction's `txs` row is not that
   copy → the copy goes into `held_for_pending` whatever step 3 decides (memory only). Pending blocks in
   `waiting_on_tx[entry]` → remove the transaction from their missing sets;
   those with nothing missing go to 4.5 step 9. If one of them joins the current chain, the transaction is
   included and the steps below are skipped.
3. A transaction the node holds as a `txs` row of the body alone (8.7) gets here only as a copy whose signature
   verified, fetched or submitted locally: that copy replaces the row if it is signed by the keys the row was
   written with. Then check the transaction against the state at the tip (4.4 steps 4 and 5): **pool**,
   **`waiting`**, or **refused**. A copy that enters the pool becomes the `txs` row of its body, in place of a
   row signed by other keys: such a row is the copy of a block off the current chain or of a body alone, and
   execution does not read it, since a block runs under the keys its list names (item 35). A block's copy may
   be signed by keys that are not the account's, which the pool refuses (4.4 step 4); were the row to stay,
   it would keep the account's own copy out of the pool for good. A held copy offered again that is refused
   for a rule gives way to the announced or submitted copy (4.3 step 1).
4. Pool: replacing the sender's pool transaction → the replaced one moves to `waiting` (its `pool_members` row is
   deleted; its `txs` row too, unless a stored block references it; a pending block that lists it keeps it in
   `held_for_pending`). Pool full and no replacement → refuse
   the transaction unless its priority fee in the next block is above the pool's lowest and not below
   `last_evicted_priority_fee`; then E7. Memory:
   insert into `pool`, `by_sender`, `by_priority_fee`; remove this copy from `held_for_pending` (a copy of other
   keys a pending block lists stays). DB, one write batch:
   `txs[tx_hash] = (body, authorization)`, `pool_members[tx_hash] = first_seen`.
5. `waiting`: insert into `waiting` (memory only; nothing is written).
6. Pool only. Producing: recompute `template`; restart the search for an AuxPoW if it changed (6.5).
7. Pool only. Network: `TxAnnounce` to pool peers not in `known_inventory` for it (2.2).

**E2. A transaction arrives and its signature does not verify** (4.4).

1. `invalid_signatures`: insert `(tx_hash, H(authorization bytes))`.
2. *Policy* (4.8): DB: `bans[peer IP] = now` (`banned_at`); disconnect.
3. `in_flight`: ask the next fallback announcer, if any.
4. A pending block needing this transaction stays pending until a valid signature arrives.

**E3. A block passes stateless validation** (4.5 step 9; any branch). Pending blocks are memory-only; a block reaches
the disk only here. Its state is not validated yet.

1. DB, one write batch: `txs[tx_hash]` for each copy held for it in `held_for_pending`, which leaves that map,
   unless `txs` already has a row of it. That row stays as it is, except that a row of the body alone gives way
   to a copy signed by the keys it was written with, as in E1 (8.7): the `tx_hash` covers the body alone, so a
   held copy may be signed by other keys than the row's, and the row is the copy of the pool or of the
   blocks stored with it, until a copy the pool takes replaces it (E1 step 3). *Open* (item 35): such a
   block is stored without its copy;
   `headers[block_hash]`
   (status: stored); `block_txs[block_hash]`;
   the block hash and position in `tx_blocks[tx_hash]` for each of its transactions.
2. Neither the pool nor `accounts` changes: a block affects them only when it joins the current chain (E4).

**E4. A block is connected to the current chain at height `h`** (it extends the tip; during a switch, once per block
of the new branch, oldest first).

1. Executor: `apply_kinds(block)` (4.2, item 34): the release phase, then each transaction, under the keys the
   block's list names for it (4.4 step 3), whatever the keys of its `txs` row. Invalid → E8 instead; nothing
   below happens.
2. DB, one write batch: `main_chain[h] = block_hash`; `chain_meta.tip`; the state rows the block changed, of every state table (4.2); `block_undo[block_hash]`;
   `block_signer_keys[block_hash]`; `block_releases[block_hash]`, the hashes and effects of all rows its release phase examined;
   `transfer_status[(tx_hash, block_hash)]` for each transfer that waits it requested and each row its release phase examined; delete
   `pool_members[tx_hash]` for each of its
   transactions that is in `pool`.
3. Memory: remove those transactions from `pool`, `by_sender`, `by_priority_fee`. Their data stays in `txs`: the block
   references it.
4. `touched`: add the block's senders, recipients and reward address.
5. `NodeMetrics` counts the outcomes of the block's release phase (item 30) by effect. A block of an interval
   synced from proofs (8.5) is counted the same way.

**E5. A block is disconnected from the current chain at height `h`** (a switch, once per block of the old branch,
newest first).

1. Executor: `revert(block, block_undo[block_hash])` (4.2).
2. DB, one write batch: delete `main_chain[h]`; `chain_meta.tip`; the state rows the revert changed, of every state table; delete `block_undo[block_hash]`,
   `block_signer_keys[block_hash]`, `block_releases[block_hash]`, and `transfer_status[(tx_hash, block_hash)]` of
   each of its transactions and of each transfer that row names. The block
   stays in `headers` / `block_txs` /
   `tx_blocks` as a side-chain block.
3. `returning`: add its transactions. `touched`: add its senders, recipients and reward address.

**E6. The tip changed** (after one E4, or after a whole switch of E5s and E4s, 4.6).

1. **Place again the transactions of every changed account**, against the new state. The accounts: those in
   `touched`, and the senders of the transactions in `returning`. For each such account, take all its
   transactions the node holds outside the current chain: its pool transaction, its `waiting` transactions, and
   its `returning` transactions that no block of the new current chain includes (`tx_blocks` ∩ `main_chain`).
   Remove them from the pool and `waiting`, and check them one by one as new ones (4.4 steps 4 and 5, E1 from
   step 3, no authorization verified), lowest nonce first and, within a nonce, the pool transaction first and
   then highest `priority` first: pool, `waiting`, or dropped. The pool transaction goes first because a tip
   change is no new offer: while it still passes the checks it keeps its slot, and another of the sender's
   takes it only as on arrival (4.4 step 4: a stronger signer set, or the margin with the same set). A `txs` row that holds the
   body alone (8.7) is not placed, since the node puts in its blocks only transactions it can serve (2.3):
   its data stays with its block, and it enters the pool only when a copy whose signature verifies arrives
   (E1 step 3). After a revert, check every other pool and
   `waiting` transaction again as well: a revert can remove a recipient's record, which raises the gas of a transaction that pays it, and
   the sender's balance may no longer cover it.
   After a revert, the one with the account's nonce is live again; one with a later nonce is ahead and is
   dropped.
   - A transaction that enters the pool is announced if this node never announced it. A returning transaction is
     **not announced again** (propagation is one-shot).
   - Dropped (expired, 5.4; a nonce ahead; or a balance no longer covered): DB: delete `pool_members[tx_hash]`, and delete
     `txs[tx_hash]` if no stored block references it (moving it to `held_for_pending` if a pending block lists it). A returning transaction's data stays on disk
     in any case, as part of the side-chain block.
2. Clear `touched` and `returning`.
3. **Age:** drop `waiting` entries older than `waiting_ttl` (short: a few block intervals), and pool transactions
   whose `first_seen` is older than `pool_tx_ttl`. A TTL is the node's own housekeeping, not expiry: in the
   protocol a transaction expires only by its nonce (5.4), so one this node dropped is still valid if another
   producer includes it in a block, and is then fetched like any missing transaction.
4. Pool below its limit again → clear `last_evicted_priority_fee` (*policy*).
5. Producing: recompute the next block's base price (from the tip header's base price and gas), build
   `by_priority_fee` again at that price, and recompute the `template`; restart the search for an AuxPoW (6.5).

**E7. The pool is over its limit.**

1. Pop the last entry of `by_priority_fee`.
2. `last_evicted_priority_fee` = its priority fee in the next block.
3. Remove it from `pool`, `by_sender`, `by_priority_fee`; DB: delete `pool_members[tx_hash]`, and delete `txs[tx_hash]` if no
   stored block references it (moving it to `held_for_pending` if a pending block lists it).

**E8. A block fails state validation** (`apply` reported it invalid: 4.5 step 10 or 4.6 step 4).

1. DB: set `status` = failed state validation in `headers` for the block and for every stored descendant. The verdict
   is permanent: it depends only on the block and its ancestors.
2. Drop its pending descendants (4.5 step 8).
3. Fork choice ignores marked blocks from now on. No peer is penalized.

**E9. Restart.**

1. Read `chain_meta.tip`.
2. **State:** nothing to rebuild. Table `accounts` is the state after the tip, since E4 and E5 write both in one
   batch; a crash in the middle of a fork switch leaves the tip and the state at the same intermediate block, and
   fork choice continues from there. The account cache starts empty and fills on demand.
3. For each `pool_members` entry: load the body from `txs` and check it against the state again (E1 from step 3).
   No signature is verified again: a pool transaction's row holds its authorization, since a row that holds
   the body alone is never pooled (8.7). One not placed back in the pool (refused, or in `waiting`) loses its `txs` row too, unless a stored
   block includes it.
4. Load `bans`; a ban is active while `banned_at + ban_duration > now`. The connection manager is given the active
   bans before it dials or accepts anyone, so that a banned address is not dialed after a restart either (4.8).
5. Run fork choice (4.5 step 10) from the stored tip before serving requests. Search all stored branches
   again after each failed switch. Run E6 once for the final tip, even if it did not change, so the node
   publishes its tip and builds its template without waiting for another block.
6. Every other map in 5.2 starts empty. `txs` needs no cleanup: the transactions held only for pending blocks were
   in `held_for_pending`, and went with the blocks.

**E10. Announcements and requests** (section 2).

- `TxAnnounce` received: add the peer to `known_inventory`; already held → ignore, unless it is not in `waiting`
  and is held only with a reverted block (in `txs`, in neither the pool nor a block of the current chain) or for a
  pending block (in `held_for_pending`): then it is placed from the data held, with no fetch and no second
  verification (a `txs` row that holds the body alone is not placed; once no pending block lists it and no
  block of the current chain includes it, it counts as not held, 8.7), and announced like a new one if it
  enters the pool; refused for a rule, the announced copy is fetched (4.3 step 1). A pending block that misses
  a copy of it makes the peer a source of that copy whatever the node holds. In `in_flight` → add the
  peer as a fallback announcer; otherwise add to `in_flight` and send `GetTxs`, to an inbound peer only once
  its delay ended (4.3 step 3).
- A request times out or returns `NotFound`: move to the next fallback announcer; none left → drop the `in_flight`
  entry. If an announced pending block lacks the transaction, the block's announcers are asked for it again
  every `request_timeout_secs` (4.5 step 5).
- A peer announces a block that is pending here, or lists its header in a sync: it is asked for the block's
  missing transactions that have no `in_flight` entry, and becomes a fallback for those that have one.

### 5.4 Expired transactions and reorgs

A transaction is **expired** on a chain once that chain includes a transaction of its sender with the same nonce:
itself or another one. There is no other expiry. Expiry is therefore per chain, and a reorg can expire a live
transaction or revive an expired one. Take `T` = (sender `A`, nonce `n`):

| Before the switch | On the new chain | What the node does |
|---|---|---|
| `T` in the pool | a block includes another transaction of `A` with nonce `n` | `T` expires: dropped in E6 step 1 (`A` is in `touched`) |
| `T` in the pool | a block includes `T` | `T` leaves the pool (E4); its data stays with the block |
| `T` in a reverted block | nonce `n` of `A` is free | `T` is live again: checked from disk (E6 step 1), no signature verified (a row that holds the body alone is not placed, 8.7). Pool if `n` is `A`'s nonce and the balance covers it, else `waiting` |
| `T` in a reverted block | a block includes another transaction of `A` with nonce `n` | `T` is expired here: refused in E6 step 1. Its data stays with the reverted block, which is now a side-chain block; a switch back applies that block as it is |
| `T` in a reverted block, and earlier transactions of `A` in other reverted blocks | none of them included | the one with `A`'s nonce returns to the pool. `T` and the others are ahead of `A`'s nonce: not kept as live, though their data stays with the reverted blocks. The wallet sends them again in turn: a node that still holds the data places such a transaction from its announcement alone (E10) |
| `T` was dropped from the pool as expired, because a block included `T'` = (`A`, `n`); that block is reverted | nonce `n` of `A` is free | `T` is gone from this node. `T'` returns and takes the nonce, so the slot is not left empty |
| `T` in the pool or in a reverted block; the transfer that funded `A` was in a reverted block | the funding is not included (yet) | `T` is not expired, but `A` cannot pay for it now: dropped by the Balance check (E6). It comes back when it is submitted or announced again: fetched like a new one if it was only in the pool, whose data was deleted, and placed from the stored data if a reverted block still holds it (E10) |

- **Nothing here affects validity.** Whether a block is valid never depends on the pool; these rows only decide what
  this node can put in its next block.
- **Revival is free**: the transactions of reverted blocks are on disk and authorized (the blocks stay as
  side-chain blocks), so nothing is fetched and no signature is checked. A row that holds the body alone
  is the exception: it is placed only when a copy whose signature verifies arrives (E1 step 3).
- **The one loss is the sixth row.** *Policy, proposed:* accept it, and delete a transaction when it expires (unless
  a stored block lists it; one a pending block lists stays in `held_for_pending`). `A` signed both `T` and `T'` for the same nonce, so either one being included
  is what `A` asked for, and the reorg itself brings `T'` back. The alternative, keeping expired pool transactions
  for `K` blocks in case a reorg frees their nonce, stores transactions that almost never return.
- **Returned transactions are not announced again** (propagation is one-shot). A node that never
  held one learns it through a block, or from the wallet submitting it again.
- **Expiry is only as final as the block that used the nonce.** A wallet replaces or cancels `T` by getting another
  transaction with nonce `n` included; until that block is buried, a competing branch may still include `T`.
- An announced or fetched transaction that is already expired on our chain is refused by the pool with no penalty
  (4.4 step 4): the peer may be on another tip.

### 5.5 Open questions

- Pool limits: total bytes and count; `pool_tx_ttl`.
- **Should the pool be persistent?** As written, and as implemented on disk, it is: a pool transaction is written
  to `txs` when it enters the pool, `pool_members` records the membership, and a restart reloads the pool and
  checks it against the state (E9). The alternative is a pool in memory only, where a transaction
  reaches the disk only as part of a stored block. That removes `pool_members`, the disk writes and deletes on every
  pool entry, replacement, expiry and eviction, and the pool steps of E9. Its cost: the pool is empty after a restart,
  and since announcements are one-shot the node learns the old transactions again only through blocks, so a restarted
  producer builds emptier blocks until new transactions arrive; other producers still hold them. A middle way is
  Bitcoin's: the pool in memory, dumped to a file on a clean shutdown and loaded at start.
- Side-chain retention: how long to keep side-chain blocks and the transactions only they include.
- Sizes of the `invalid_signatures`, `invalid_blocks` and `known_inventory` caches; the request timeout.
- A local hash of `accounts` in the logs, per block, so that two operators can compare states when debugging. Not
  part of the protocol.
- The maturity rule for templates.
- The size of a signature. It sets the cost of everything here that moves or stores transactions: relay, the
  pool's byte limit, and full history (one signature per transaction).
- *Implementation:* the in-memory chain index (`ChainIndex` in `starknet-pq-p2p`) holds every stored header, about
  300 bytes per block, and a restart reads the whole `headers` table to rebuild it. Options: keep only
  `(parent, height, total_work)` per block and read headers from the store, or window the index near the tip.

---

## 6. Block production

What gets mined with proof of work, how a producer fills each field, and when it starts over.

### 6.1 The header and its AuxPoW

PoW is over the **block header**, through its hash. The transactions enter only through a commitment to their list
entries, each a transaction's hash with the public keys that signed the block's copy (`tx_entry`, item 35). A transaction hash covers the
transaction body, not its signature: the PoW binds which transactions a block holds and which keys signed them, not
which signature bytes were relayed.

The work itself is done on a Bitcoin-format block header (item 23). An **AuxPoW** is what proves it. Its fields,
in the order they are encoded:

| AuxPoW field | What it is |
|---|---|
| `coinbase_tx` | the Bitcoin block's coinbase transaction, without witness: exactly one Bitcoin transaction with a single input that spends nothing, longer than 64 bytes, so that it cannot be an inner node of the transaction tree, and at most 16,384 bytes |
| parent block hash | `SHA-256d(bitcoin_header)`, 32 bytes in the order SHA-256 outputs them. It is no field of its own: it is written from the header and checked against it |
| `coinbase_branch` | the sibling hashes from the coinbase, leaf 0, up to the header's Merkle root; at most 32 |
| coinbase index | 4 bytes, always 0 |
| `aux_branch` | the sibling hashes from this chain's slot up to the aux Merkle root; at most 30, none for a miner that works on this chain alone |
| `chain_index` | the slot the AuxPoW names for this chain in the aux tree, 4 bytes, little-endian |
| `bitcoin_header` | the 80-byte header the work was done on |

That is the layout of Namecoin's `CAuxPow`, the bytes merged-mining software hands in (6.8) and tools for
merge-mined chains read: the coinbase by its own length, each branch behind a count in Bitcoin's
`CompactSize`. It is the only encoding of an AuxPoW: what a node stores and what it relays.

**One encoding (a departure from the reference chains).** Namecoin and Dogecoin read that layout loosely.
They check nothing of the parent block hash, where Namecoin itself writes zeros, and they take the coinbase
with or without its witness, so one proof has many serializations there. A block hash here does not cover the
AuxPoW, so with a loose reading two nodes could hold different bytes for one block. An AuxPoW therefore has one
encoding, and the decoding of a stored row or of a peer's message refuses every other, each with its own
error and none of them normalized: a parent block hash that is not the hash of `bitcoin_header`, a coinbase
serialized with its witness or that is not the transaction the table describes, a coinbase index other than
0, a count that is not in its shortest form or is over its cap, bytes that end early or go on. The 32 bytes
of the parent block hash stay in the layout so that outside tools read a stored proof; since they are always
the real hash, they cannot differ between nodes. The loose reading is kept at one place, the mining port,
where a pool hands in a proof (6.8): what is read there becomes an AuxPoW, and the AuxPoW is stored and relayed in
its one encoding.

An AuxPoW is the proof of work of a header when all of these hold, checked in this order:

1. `SHA-256d(bitcoin_header)`, read as a number the way Bitcoin reads it, meets the header's `difficulty_target`:
   the whole 256-bit number is at most the target in full. The Bitcoin header's own target is not read.
2. The transaction ID of `coinbase_tx`, hashed up `coinbase_branch` as leaf 0, is the Merkle root in
   `bitcoin_header`.
3. Its input script holds the magic bytes `fa be 6d 6d` exactly once, followed by the aux root, the tree size
   and a slot nonce. The tree size is two to the power of the length of `aux_branch`.
4. The block hash, hashed up `aux_branch` from the slot that the slot nonce, the chain ID and the tree size fix,
   is the aux root.
5. `chain_index` is that slot, as Namecoin's and Dogecoin's `CAuxPow::check` ask last.

Steps 2 to 4 leave one unit of work one block to commit to. Nothing else of the Bitcoin block is checked: not its
previous block, its time or its other transactions, so it need not be a Bitcoin block at all. Byte orders and the
slot formula are those of Namecoin's `CAuxPow::check`, so that existing merged-mining software produces a valid
AuxPoW; magic bytes are required, where Namecoin still accepts a coinbase without them. The chain ID is a network
parameter (`0x5350` on the devnets).

| Field | Source |
|---|---|
| `parent_hash` | the current tip (always fully validated), never a pending or side-branch block |
| `height` | the tip's height plus one (item 37) |
| `tx_list_commitment` | **simple Merkle root** of the ordered transaction list of the template (6.2): each leaf is a `tx_entry`, a transaction's hash with the public keys that signed the copy the block holds (item 35), under the tag `SNPQ/TX-LIST/LEAF/v0`. Hash function to be decided; leaf/node domain separation, the odd-node rule and the value for an empty list are fixed with it. Lets a light client be shown that one transaction, signed by those keys, is in a block |
| `release_commitment` | Merkle root of final releases in examination order (item 30). Each leaf contains the original 32-byte transaction hash followed by 0 for accepted or 1 for rejected. Both rejection reasons share the same tag. Reschedules add no leaf. With no final release the root is the empty-list root. Leaf, node and empty-list hashes have their own domain tags (`SNPQ/RELEASE-LIST/...`). Each node derives the list from the parent state and timestamp and checks the root when applying the block (`Executor::apply_kinds`, 4.2). |
| `gas_used` | sum of the gas of the block's transactions, each in the state it executes against (6.2); ≤ `block_gas_limit` |
| `base_price` | a `u128`, as a transaction's `price` is; from the parent header: its base price and its `gas_used` (EIP-1559 style). Every included transaction executes, so the parent's `gas_used` is its paid gas; no lagged field is needed. Rounded down, and by at least one unit when the gas is off the target (item 19) |
| `reward_address` | the producer's reward account, from the config (6.4) |
| `timestamp` | the local clock, or one second after the parent's timestamp if that is later (6.3) |
| `difficulty_target` | the difficulty adjustment over the ancestors, in Bitcoin's compact form (below) |

The 172-byte header commits to final releases through `release_commitment`. It has no state
root. A difference confined to reschedules or rejection reasons cannot be detected from
the header alone.

**The target is compact** (decided 2026-12-09). A header holds its target as Bitcoin's `nBits`: 4 bytes,
little-endian, a size in bytes and three bytes of the number, read and written as Bitcoin's `SetCompact` and
`GetCompact` do. In full it is a 256-bit number, and an AuxPoW meets it as Bitcoin's does (step 1 above). A header
whose target is not one of these does not decode, so it is refused where it enters, as any malformed message is:

- negative, zero, or too large for 256 bits, as Bitcoin refuses them;
- easier than `0x207fffff`, the easiest target of Bitcoin's regtest, which half of all hashes meet;
- harder than 2^64, `0x09010000`. This bound is this chain's own, where Bitcoin has none: it keeps a block's
  work below 2^192 and so a chain's work within 256 bits (2.0), and no network comes near it;
- not the compact form `GetCompact` gives its number. Bitcoin accepts such a header, since its hash covers the
  four bytes as they are; here one target has one encoding.

A rule that computes a target does it in full and rounds down to the compact form, toward the harder target, as
Bitcoin does.

### 6.2 Choosing the transactions

A block with one invalid transaction is invalid, and its proof of work is lost. So the producer takes transactions
only from the pool: each is valid on the tip's state, and there is one per sender (5.2). Transactions in `waiting`
are never candidates.

Template = pool transactions that are **mature** and **eligible**: `price ≥` the next block's base price (this is
where it is checked). They fill `block_gas_limit` as fully as possible, in the order of `by_priority_fee`: highest
priority fee in the next block first, since the priority fees are what a block earns its producer beyond the
constant reward. *Policy:* ties by earliest `first_seen`. The order inside the block is the selection order.

The block is valid by construction: any set of pool transactions passes Nonce and Balance (5.2). The producer
executes the selected transactions in order, each against the state after the previous one, to get the header's
`gas_used`; the selection itself fills the limit by their gas at the tip, which is never less. Neither
holds for the transaction kinds of item 30: the selection is executed once, and a transaction that fails or does
not fit is left out (item 34).

A consequence of a single live transaction per account in the pool: through the pools, an account's transactions
confirm at least one block apart. The wallet sends the next one after the block with the previous one, and it can
go in the block after. This is a rule of the pool, not of a block (4.1).

Maturity: a transaction first seen at least `maturity_delay` ago, so that most peers already hold it and the
block validates without a fetch. Value *open*.

### 6.3 Timestamp rules

A header's timestamp is its producer's claim: no node can check it against the time the block was made. Three rules
bound it. They matter because the difficulty adjustment reads header timestamps, and because a delay counted in
block timestamps is only as long as those timestamps are honest.

- **Validity:** `timestamp >` the parent header's. A failure is a protocol violation, as a wrong target is. The
  chain's time never goes back, so a period of the difficulty adjustment never measures a negative time, and
  Bitcoin's "time-warp" (old timestamps after a period's last block) is not possible. Bitcoin's own rule, above the
  median of the previous 11 blocks, is not taken: it lets one producer stamp a block several
  intervals in the past.
- **Validity:** `timestamp ≤ MAX_BLOCK_TIMESTAMP`, which is `u64::MAX` minus 365 days in seconds.
  This leaves room for every allowed delay. A later timestamp is a protocol violation.
  A node refuses to start with a genesis header that exceeds this limit.
  Execution refuses a later time itself (`TxFailure::TimestampPastBound`), for a caller that names its own, and a
  stored row that holds a later time (of a request, or of an alert) does not decode.
- **Local acceptance, not validity:** a node does not accept a block stamped more than `F` seconds ahead of its own
  clock (`max_future_timestamp_secs`). The answer depends on when it is asked, so the block is not marked invalid
  and its sender is not penalized: an announced block is dropped, and a header sync stops at such a header without
  holding the peer to the work it claimed. The node learns the block again from the next announcement it cannot
  link. The chain's time is thus at most `F` ahead of real time, as long as honest nodes hold the bound.
- `F` is 60 seconds on the devnet, **a placeholder**: Ethereum's proof-of-work chain used 15, Bitcoin uses two
  hours. It must cover the disagreement between honest clocks, and every delay measured in block timestamps must be
  well above it, since one producer can shorten such a delay by up to `F`.
- The producer stamps `max(now, parent timestamp + 1)`: after a parent stamped ahead of its clock, its blocks carry
  the parent's time plus a second until the clock catches up. It builds no block stamped past `F` ahead of its own
  clock, which no node would accept yet, and waits for the clock instead.
- A chain therefore shows at most one block a second: blocks that come faster are stamped a second apart, run the
  chain's time ahead of the clock, and stop at `F`. The difficulty adjustment cannot see an interval under a second,
  so a network's block interval must be well above one.
- Clocks are not synchronized by the protocol: a node uses its system clock, which its operator keeps right (NTP).
  A producer whose clock runs more than `F` ahead has its blocks ignored until their time comes.
- Not checked: a block candidate a producer gives a miner is held to the validity rule and not to `F`.
- *Implemented on the devnet, as its own rule and not a decision of this design:* the difficulty
  adjustment, as in Bitcoin. The target is set again once per period of 60 blocks (Bitcoin's 2016 are two
  weeks of its blocks), to the period's target times the time the period took over the time
  it should have taken at the network's block interval, by at most a factor of 4 either way, computed in full and
  rounded down to the compact form (6.1). A target that would pass a limit takes the limit: the easiest target
  like Bitcoin's `powLimit`, and the hardest, 2^64. The starting target is 2^256 − 1 over `--difficulty`, rounded
  down the same way; a difficulty below 2 has no target a header may hold, and the command line refuses it. A period is timed from the
  last block of the period before it to its own last block; the first period from its first block, since the genesis
  timestamp is a constant. Bitcoin times one interval less than it expects; the devnet does not. A producer that
  lies about the time of a period's last block, within the rules above, stamps it at most `F` ahead or as far back
  as a second after its parent, and the next period, timed from the same block, moves the other way. The rule is `DifficultyAdjustment` in `starknet-pq-devnet`; the protocol crates
  only ask the rules they are given for the next target.

### 6.4 The reward

The header names the producer's account, `reward_address`, as a coinbase output does in Bitcoin. The reward is
minted into that account's balance when the block is applied (4.2) and removed when the block is reverted. The
producer configures the address once; nothing per block is managed.

The reward is a constant, `R₀`, a config value. It does not depend on what the block holds.

What a transaction pays, per unit of its gas (the fields are item 14's):

- the block's **base price**, which is **burned**: it leaves the supply. The transaction names the most it pays
  per unit of gas in all (`price`), and a block may include it only if `price ≥ base_price`;
- its **priority fee**, which goes to the block's producer: what `price` leaves above the base price, up to
  `priority`. `priority_fee = min(priority, price − base_price)`.

So applying a block credits `reward_address` with `R₀ + Σ gas × priority_fee` over its transactions, after the transactions
(4.2), and reverting it removes the same amount: both are functions of the header and the block's transactions.
The supply changes by `R₀ − Σ gas × base_price` per block.

**No waiting period for spending a reward.** It can be spent from the next block. Bitcoin
makes a reward wait 100 blocks so that a reorg cannot invalidate transactions that spent it; here such a
transaction is simply not valid on the new branch, and moves to `waiting` (5.4).

### 6.5 When the template is rebuilt, and who mines it

A producer builds templates and mines none (item 24). A **block candidate** is a header of one of its
templates, made for the reward address a miner names in `createauxblock` (6.8); it carries the timestamp of its
template, fixed when the template was built. A rebuild below makes no candidate: a call makes one, from the
template of that moment, and 6.8 ("In the code") says which candidates the producer remembers and when a
call gets a new one in place of the one it had. A proof for a remembered candidate is the only way a
producer's block is made: a template that no call made a candidate of is not remembered. A tip change, or a
sync that stops block production, forgets every candidate.

The search is memoryless, so restarting costs nothing. Events refer to section 5.3.

| Event | Changes | Rebuild |
|---|---|---|
| New tip: own or another's block (E6) | parent, base price, target, state, pool | always |
| Switch to a fork (4.6) | same; transactions of abandoned blocks are in the pool again | always, after the switch completes |
| A transaction enters the pool and is mature (E1, or its maturity time passes) | transaction list, gas | *policy:* if it fits; rebuild at most once per second |
| A transaction in the template is evicted or replaced (E7, 4.4 step 5) | transaction list, gas | yes |
| Clock tick | `timestamp` | *policy:* with the rebuilds above, at least every few seconds. The block's gas and the root of its transaction list depend on the tip and the ordered transactions alone, so a rebuild that leaves both as they were reads no transaction from storage and hashes nothing; the same holds when mining resumes after a peer's sync |
| A pending block arrives | nothing | no: never build on a pending block |
| A competing block at the same height | nothing, unless fork choice switches | only on a switch |

**Own block found** (a proof for a remembered candidate, 2.7): the AuxPoW is checked like any other
(6.1); the rest of stateless validation holds by construction; store it (E3), apply it (E4, E6), announce it to
all peers (2.7), and start the next template on top of it. Its transactions were in the pool when the candidate
was built, but one may have left it since (replaced, or aged out) and lost its `txs` row: it is written again with
the block, from `held_for_pending`, from `waiting`, or from the bodies kept for remembered candidates (item 34: one
a later template dropped as failing). If one is held nowhere any more, the block cannot be stored and
the AuxPoW is dropped; the next candidate takes its place. Keep building on it until a chain with more work
appears.

### 6.6 Genesis and the first blocks

**The genesis block** is part of the network configuration. It is not mined and not validated: it is valid by
definition, as in Bitcoin. It has no parent, no transactions and no reward. Its header carries what the rules need
to start from: the initial difficulty target, the initial base price and a timestamp. Its hash identifies the
network (every block locator ends with it, section 3). It is never reverted: it is the deepest possible fork point.

**The state after genesis** is a config value, `genesis_accounts`: a list of (address, balance). It is **empty** on
a real network: every account has balance 0 and nonce 0. A development network may fill it, to have funded
accounts from the first block.

**Block 1** is valid by the ordinary rules:

- its parent is the genesis hash, and its AuxPoW carries the work of the initial target (genesis itself has no
  AuxPoW);
- its transaction list is empty. With an empty state it has to be: no account can pay, so any transaction fails
  the Balance rule. An empty block is valid (4.1);
- its `gas_used` is 0, and its base price is computed from the genesis header like that of any other block;
- applying it mints `R₀` into its producer's `reward_address`. That is the first balance on the chain.

So the rewards create the chain's supply. Blocks stay empty until a producer that was paid sends a transaction;
its transaction is valid on the state from the block after its reward, enters the pool (4.4) and can be included.
No rule is special for the first blocks.

### 6.7 Open questions

- The value of `R₀`.
- The gas costs: the cost of a signature verification, of a balance change, of a byte of the body and of a new
  record (4.1). Gas charges for the authorization by the signatures the definition requires, one under the
  default definition, and not by its size, which the scheme fixes. The cost of a
  verification must be high enough that verifying a full block's signatures fits well inside a block interval.
- Template rebuild interval: a default (suggest 1 s). `maturity_delay`.
- The pool interface (6.8): the fields and byte orders of `createauxblock` and `submitauxblock` are Namecoin's
  (6.8, step 2), to be checked against the pool software they are tested with and confirmed with miners before
  they are frozen (requirement 3); whether the producer tells the pool that a new candidate is ready, where the two calls leave the pool to
  ask again; how long a producer keeps a candidate a pool may still submit a proof for.
- The value of `F`, the bound on a timestamp ahead of the local clock (6.3).

---

### 6.8 Mining pools: the plan, and what of it is built

This subsection says where merge mining is going, so that changes to what is in the code go the same way. What
it plans is not in the code: the change of the stored and relayed format. The two calls are built. Where it describes the AuxPoW and its check as they are today, it says so.

**What is asked.** The requirements behind the implementation design ask that a Bitcoin pool mines this chain
with what it already runs for other merge-mined chains: no change to ASICs, firmware or Stratum, one commitment
in its coinbase, and a node of this chain beside it (requirements 2 and 3). The reward goes to the miner's
address (requirement 8).

**What is decided.** A pool builds its own blocks: it runs a producer of this chain as a daemon
beside its own software, talks to it by RPC, and is paid as a producer. The whole block reward goes to the
header's `reward_address` (6.4), which is the address the pool names. No rule pays whoever did the work apart
from that, and an AuxPoW names nobody (6.1). This answers the requirements' open question of whether miners build
blocks themselves or commit to another party's.

A producer that serves these calls takes `reward_address` from the call, not from its config. That departs from
6.4, where the producer configures the address once, and it is what pool software expects: the pool, not the
daemon's operator, says where each candidate pays. Consensus is the same either way, since a block pays the
address its header names whatever chose it. The configured address is still in the templates a producer
emits (6.5), which no miner is given: every block a miner makes pays the address of its call.

**How a pool and its producer talk.** Through the two calls merge-mined chains since Namecoin offer, as JSON-RPC
on the producer:

1. The pool calls `createauxblock(address)`, with the address it wants the reward at.
2. The producer builds a candidate whose `reward_address` is that address, and answers with the candidate's
   block hash, the chain ID and the target. The answer has the seven fields of Namecoin's: `hash`, `chainid`,
   `previousblockhash`, `coinbasevalue`, `bits`, `height`, and the full target, named `target` or `_target`;
   and one of its own, `coinbasevaluebaseunits`.
   A hash is written as Namecoin writes one, the hex of its bytes in reversed order; the full target as the
   hex of its bytes, least significant first; `bits` as the eight hex digits of the compact target. The
   miner's reader of the answer (`aux_block` in `starknet-pq-miner`) refuses any other form, and `bits` that
   are not the compact target of a header (`compact_target::CompactTarget::from_bits`); it does not compare the
   full target with `bits`.
3. The pool mines Bitcoin as it always does, with that hash in its coinbase's aux Merkle tree.
4. When a Bitcoin header meets this chain's target, the pool calls `submitauxblock(hash, auxpow)` with the proof.
5. The producer checks the proof against the candidate of that hash (6.1), stores the block and relays it. The
   reward is the candidate's, so it goes to the address of step 1.

**What that needs of this chain.**

| | Need | State |
|---|---|---|
| 1 | The hash the pool is handed is exactly what the proof commits to, since pool software puts it in its tree as it is | done: the leaf is the block hash (6.1) |
| 2 | The proof is checked by the rules pool software builds it for | done for a proof with the magic bytes: 6.1 takes Namecoin's `CAuxPow::check` for the leaf, the byte orders and the slot formula, and is tested on a recorded Dogecoin block and, with its work, on a recorded Namecoin block. It is stricter in three ways: the magic bytes are required, the coinbase is parsed in full, and it must be longer than a Merkle node. A proof Namecoin accepts without the magic bytes is refused here; step 2 of the order of work shows whether pool software sends any such proof |
| 3 | The producer reads the proof in the bytes a pool sends | done: `submitted_aux_pow::read_submitted_aux_pow` reads Namecoin's `CAuxPow` serialization as loosely as the reference chains do, with or without the coinbase's witness and whatever the parent block hash, into an AuxPoW, and is tested on the recorded Dogecoin block, on recorded Namecoin blocks whose parent header is in Bitcoin's format (one checked with its work against the block's own target) and on the proof Namecoin Core's test helper makes. It refuses a proof whose coinbase index is not 0, as Dogecoin does, and one whose transaction is not a coinbase an AuxPoW holds. The chain index is kept as written, and the check of 6.1 holds it to the chain's slot. The recorded blocks whose proof has the hash of the parent header are, byte for byte, the encoding of their AuxPoW. Nothing else converts between the two: a miner that submits its own proof hands in the encoding of its AuxPoW |
| 4 | The producer offers the two calls | done: `aux_calls` in `starknet-pq-api`, on the mining port of a devnet node (see "In the code" below), tested through the miner's client |

**One format, the pools'.** What a node decodes, stores and relays is the AuxPoW in the layout pools
serialize it in, in one encoding of it (6.1). A proof as a pool hands it in is read loosely and becomes an AuxPoW:
a proof that is already that encoding is stored byte for byte, and any other is stored as the encoding of its
AuxPoW, with the hash of the parent header in the parent block hash and the coinbase without its witness.

**Order of work.**

1. The two calls on the producer, which hand the proof, through the reader of the standard AuxPoW bytes,
   to the check of 6.1 (built).
2. A run against existing pool software on a local network: the pool fetches a candidate, mines it, submits the
   proof, and a second node accepts the block and sees the reward at the pool's address. It comes right after
   the calls because the devnets' miner and the producer are written together, so a misreading of the calls
   would be in both and no test of ours would show it; software written elsewhere can. It is run by hand, not
   in CI, and of the steps below only the last waits for it. Not run yet.
3. The devnets' miner becomes a client of the same two calls, so that a devnet runs what a pool runs (built,
   see "In the code" below; it is the only miner the devnet's binary, scripts and flows have).
4. Miners use the mining API. The node stores and relays the AuxPoW layout in section 6.1.

**Network identity (requirement 7).** A proof commits to a block hash, and a block hash commits to its chain
down to genesis. Two networks differ in their genesis block, so a proof for a block of one is a proof for no
block of the other. A fork shares its blocks up to the fork point, and a proof for one of those is a proof for
the same block on both sides. The chain ID separates this chain from the other chains in one pool's tree; it is
not what separates this chain's networks.

**In the code: the candidates of the calls.** The node's side of `createauxblock` is built
(`Node::candidate_for`), and so is its side of `submitauxblock`, below. A process reaches both through its
node's handle (`NodeHandle::candidate_for` and `NodeHandle::aux_proof_submitted` in `starknet-pq-net`), whose
service logs the warning at the cap. The port that serves them is built
(`mining_server::serve_mining` in `starknet-pq-api`), and so are the two calls on it, below: it answers `POST /` alone, 404 for
another path and 405 for another HTTP method, with no CORS headers, and asks for HTTP basic authentication
unless that is turned off. A credential is a user and a password, kept as a digest, or a user and a salted
hash of its password in the format of Bitcoin Core's `rpcauth` (`user:salt$hash`, the hash HMAC-SHA256 of the
password keyed with the salt's text), of which there may be several; what a caller presents is compared with
each in constant time. A caller without one is answered 401 with the challenge `Basic realm="jsonrpc"` and no body, and one
with a wrong one waits 250 ms for that answer. Bitcoin Core makes it wait as long, on one of a few worker
threads; here the wait holds no thread, so it delays each guess and bounds none made in parallel. The
credential's header is taken off a request before the JSON-RPC service gets it, and one longer than 4,096 bytes is
refused unread; a user and a password too long for such a header (3,066 bytes with their colon) are refused as a
credential, and so is a salted hash of a user that long. A process can also make a credential for itself (`mining_cookie::CookieFile`), as Bitcoin Core's
`.cookie`: the user `__cookie__` with a password of 64 hex digits from 32 random bytes of the operating system,
new at every start, written as one line `__cookie__:<password>` to a file that only its owner reads (on Unix), and removed
when the process drops it. A devnet `run` process serves the port with `--mining-listen`
(`mining_rpc_config` in `starknet-pq-devnet`): its credentials are `--mining-user` with `--mining-password`,
`--mining-auth` for each salted hash, and the cookie, written at `--mining-cookie-file` when that is given and
otherwise at `.cookie` in the data directory when there is no other credential, once the node holds its data
directory and has bound the port; `--mining-no-auth` turns authentication off. With authentication on and no
credential, cookie path or data directory the process does not start. A call and its answer are read and
written as pool software does (`mining_call` in `starknet-pq-api`), not as JSON-RPC 2.0 alone: the request's
`jsonrpc` member may be `"2.0"`, `"1.0"`, anything else or absent, its parameters are given by position, and
the answer always has `result`, `error` and `id`, with `"jsonrpc":"2.0"` beside them to a call that says it is
JSON-RPC 2.0. A batch is refused (-32600), which Bitcoin Core serves. JSON that is neither an object nor an
array is a parse error (-32700), as in Bitcoin Core. A call without an `id` is answered with `id` `null`. The HTTP status of an error is Bitcoin
Core's: 404 for a method that is not found, 400 for an invalid request and 500 otherwise, and 200 for the error of a call
that says it is JSON-RPC 2.0; a request that is no call gets 400 or 500 whatever it says. The port answers its calls with it (`mining_call_service`): a request body longer
than the limit (256 KiB by default) is answered 413, and the calls of a connection beyond those served at once
(256 by default) are answered 429; a connection carries one call at a time, so as many calls are answered at
once. The port accepts its connections itself and serves each as HTTP/1.1 (`mining_server`), not through
jsonrpsee as the API does, which limits the time a request takes to arrive for the first request of a
connection alone (30 seconds), and for no request's body. A caller has 30 seconds to send a request's head, counted from when the
connection opens or the answer before it is written, and then 30 seconds for its body; a connection whose head
or body takes longer is closed without an answer, so one that is open and sends nothing is closed after 30
seconds. The value is the default of Bitcoin Core's `-rpcservertimeout`, which there is the longest a connection
may be silent; here a request is bounded as a whole, at twice that. The port counts, for the process's
metrics, its calls by method, each `submitauxblock` by its outcome (stored, or the one reason it was not), and
the requests it refused before it read a method, by reason (`mining_counters`). The two calls are built on it (`aux_calls`), and a devnet node's port serves them. `createauxblock`
takes one string, the address as the API writes it (`0x` and 64 lowercase hex digits; -5 otherwise), and answers
Namecoin's seven fields, the full target under the name `target`, or under `_target` on a port told so
(`aux_calls::TargetName`; `--mining-target-name` on a devnet node): Namecoin Core answers `_target`, and Dogecoin
Core `target` unless it is told to answer as Namecoin does, so pool software reads one or the other. A node with
no candidate answers -10. `coinbasevalue` is the candidate's credit, the block reward and the priority fees of
its transactions, in units of 10^-8 STRK and rounded down, a JSON whole number (`coinbase_value`): the reference
chains put a 64-bit amount of 10^-8 of their coin there, and pool software reads the field as a whole number into
64 bits, while amounts here are 128-bit and in a finer unit. The exact credit is answered beside it as
`coinbasevaluebaseunits`, a string of decimal digits in base units, a field of this port's own that pool software
ignores. The conversion reads the unit's decimals from one constant, `ledger_core::UNIT_DECIMALS`, 18 (item 15);
with it a devnet's `coinbasevalue` is 0, its amounts being far below one unit. The rounding refuses no candidate: one that credits less than a unit is answered 0. Only a credit past the
64-bit bound is refused: a credit that `coinbasevalue` cannot say in 64 bits is a
broken invariant, answered -32603 with the amount and no value in its place
(`coinbase_value::CreditPastCoinbaseValueError`): a credit is paid out of balances and the block reward, so it is below
the supply, and the bound is 2^64 units of 10^-8 STRK, about 1.8 x 10^11 STRK. Nothing in the rules caps the supply
there; a network's parameters keep it below. `submitauxblock` takes two strings, the hash as `GetHex` writes it and the proof as hex, both read in
either case: a hash that is not 64 hex digits is answered -8, and a proof that is not hex, or longer than 32,768
bytes, -22, before the node is asked. Then -10 while syncing, -8 for an unknown hash, -22 for a proof that does
not decode, `false` for a proof that fails, or passes and its block does not join the chain (a transaction of
it is gone, so it is not stored, or its state validation fails, which leaves it in storage off the chain), with
the reason logged as a warning, and `true` when the block joins the chain, as the new tip: a candidate extends
the tip, and one of an earlier tip is no candidate any more (-8), so no valid block of a proof lands on a side
branch. Either call is answered -1 for another number of parameters and -3 for one that is not a string,
as Bitcoin Core does. The port also answers `help` (`help_call`), since pool software asks a node which calls it
has and searches the answer for the two names: without a command the usage line of every method the port serves,
under a line per category as Bitcoin Core's `help` lists its own; with a method's name its usage and a sentence;
with another name the text `help: unknown command: NAME`, which is Bitcoin Core's answer and no error. It is behind
the same credential and counted by method like the other calls. So is `getnetworkinfo` (`node_build`), which pool
software calls before it takes work, refusing a node whose `connections` is 0: it answers six fields of Bitcoin
Core's, `version` and `subversion` of the build, `protocolversion` of the peer protocol, `connections`, the
number of connections to peers that are open, one whose handshake is not done included, as Bitcoin Core counts its
own, and `connections_in` and `connections_out`, those the peers opened and those the node opened, both read in one
turn of the node so that they add up to `connections`. No other field is answered and none is made up. The node has
no value for `localservices`, `localservicesnames`, `timeoffset`, `networkactive`, `networks`, `relayfee`,
`incrementalfee`, `localaddresses` and `warnings`. `localrelay` is not published: the node's `relay_txs` says it
keeps a transaction pool and wants announcements, which is not shown to mean what Bitcoin Core's field does. A producer keeps what the
candidates of its template share, and the candidate of a reward address is that with the address: one header
hash, with no transaction chosen or executed again. Every candidate of a template carries the template's
timestamp, not the time it was made: what a block releases and what its transactions do depend on its time
(item 30), so a candidate stamped later would need the release phase and the transactions run again. The
template's timestamp stays acceptable while the tip stands: it must only be later than its parent's (6.3),
which changes only with a new tip, and the bound on how far ahead of a node's clock it may be loosens as the
clock moves. The answer holds the block hash, the
header, the height and what the block credits the address, the block reward and the priority fees of the
template's transactions (6.4). While a tip stands, an address is answered with the candidate it was answered
with before, unless the refresh time passed since that candidate was made (*policy*, 60 s by default whatever
the block interval, from 1 s to an hour) and the template's transactions are no longer the candidate's, or a transaction of the
candidate left the pool, evicted or replaced, whose block might then not be stored (6.5): the template is
rebuilt at that call if it still holds the transaction, and the address gets a new candidate without waiting
for the refresh time. In both cases the earlier candidates stay remembered. The clock alone makes none. A tip change, or a sync that stops block
production, forgets them all. The node refuses the call while it is syncing or
has no template, and where the block reward and the priority fees pass the largest amount together, which
makes the block invalid (4.2). Candidates are remembered by block hash, up to a cap (*policy*, 1,000 by default, at most
10,000): at the cap the oldest is forgotten and the answer says so, for the caller to log a warning. The same cap
bounds the bodies of 6.5 that the node keeps for candidates: a body is kept only while a remembered candidate
lists it, however many templates were built since that candidate was made, and is forgotten with the last
candidate that lists it.

**In the code: a proof for a candidate.** The node's side of `submitauxblock` is `Node::aux_proof_submitted`,
which takes a block hash and the proof in the bytes a pool sends. The hash is looked up first, among the
candidates made for reward addresses on the current tip, as Namecoin does: one that is of none is refused
whatever the bytes are. The bytes are then
read loosely into an AuxPoW (`submitted_aux_pow::read_submitted_aux_pow`), and the AuxPoW is checked
against the candidate's hash and target (6.1), the chain index it names included: a proof that names
another slot than the one the coinbase and the chain ID fix is refused. A proof that passes makes the candidate's block, as in 6.5 ("own block found"):
it is stored with that AuxPoW, and when it joins the chain it becomes the tip and is relayed, and the new tip
drops every candidate. A proof that does not decode or fails the check changes nothing and leaves the candidate
held, since another proof may still complete it. The node says which of these happened, and also where a proof
passed and made no tip: a transaction of the candidate is held nowhere any more (6.5), so that no block is
stored, or the block was stored and did not join the chain. It refuses a proof while it is syncing.

**In the code: the miner that calls.** The client's side of the two calls is built as a library in
`starknet-pq-miner`, and `spq-miner --mining-rpc URL` runs it as a process that is no node, with one
hashing thread per core unless told otherwise (step 3 of the order of work). A task
(`aux_work_fetcher`) calls `createauxblock` every second with the miner's reward address and gives the answer's
work, the block hash at the target of `bits`, to a pool of hashing threads (`hashing_pool`), each on extra
nonces of its own. A proof a thread finds is handed in with `submitauxblock` as the encoding of its AuxPoW,
which is the AuxPoW bytes the call takes; the task then calls `createauxblock` at once. A call is given
5 s (*policy*). A poll that fails, times out or answers what is not work is logged and counted, and the threads
stay on the last work answered; before a first answer they are idle. A proof is handed in once: `true` counts
as accepted, `false` as refused, a failure as failed, and none is tried again. The threads go on hashing the
same work while a proof is handed in. The task remembers its last 8 answers; a proof for a
block that is none of theirs is counted as failed and not handed in.

## 7. Open: reorgs, sync without a state root, chain proofs, block interval

Decisions so far are marked; the rest is open.

### 7.1 Requirement: frequent reorgs

Reorgs are expected to be frequent, and the design must fit them rather than treat them as rare.

- Already in the design: a reorg is `revert` and `apply` over stored blocks (4.6), from undo records and with no signature
  verified; side-chain blocks are stored, so a switch back needs no refetch; transactions of abandoned blocks are
  offered back to the pool and nothing is resent (E5, E6); pending blocks keep parent links; the first-seen rule and
  announce-on-switch.
- Cost: proportional to the transactions on both sides of the fork. State validation of side branches is deferred to
  the switch, so a branch the node never adopts costs it no execution at all.
- Open: keeping the first-seen block on a tie rests on ties being rare and therefore deliberate. With frequent
  accidental ties that argument weakens; whether first-seen alone is enough follows from the block interval (7.4).
- Asked of the testnet: stale-block rate, propagation time and reorg depth distribution as first-class metrics.

### 7.2 Sync and retention without a state root

Testnet: full history; a new node replays from genesis (section 3), applying every block and verifying every
signature. Fast sync (section 8) verifies proofs in place of the signatures of the transactions they cover
(8.5).

The protocol has no state root and no snapshot: no header says anything about the state, and no
message carries state. Inside the protocol this means:

- **A light client cannot be shown a balance**, only that a transaction is in a block (the Merkle root of 6.1).
- **A pruned node** must keep the undo records it may need to `revert` (the deepest reorg it wants to survive), and
  cannot serve syncing nodes.

**Sync without replay is a node's own choice, outside the system.** It is not the fast sync of section 8, which
replays. Instead of replaying, a node may:

1. sync the headers (section 3), so it knows block `B` is on the most-work chain;
2. obtain and verify a proof that the state after block `B` has state root `SR`;
3. download that state from wherever it is made available (data availability), and check it against `SR`;
4. load it into `accounts` and continue from `B` with the normal protocol.

Who produces such proofs, how `SR` is defined and who serves the state are not part of this design. Block validity
and the peer protocol do not depend on them, and a node that replays from genesis never sees them.

### 7.3 Chain proof (open; **not for now**)

A recursive STARK "there is a valid chain from genesis to this header with total work `W`".

- Decided: we start without it. Keep the header and the difficulty adjustment STARK-friendly (fixed-size fields,
  integer arithmetic over a short window, a simple timestamp rule) so that it stays possible.
- Decided: when it comes, it must cover **validity**, not work alone. With no state root, that proof has to carry a
  state commitment of its own between steps (the Nonce and Balance rules read the state), and to verify every
  signature inside the proof.
- What it would buy: bridges, light clients, and sync without replay (7.2). For the producer network it changes
  nothing: relay stays header-based.
- The chain proof of fast sync (8.4) is a narrower thing: which keys signed the chain's
  transactions, with no state and no work. It spares a syncing node the signatures, not the replay.

### 7.4 Block interval (open)

The interval `T` matters relative to the propagation delay `Δ`: a producer that hasn't seen the latest block mines
on the previous one, and the stale fraction is about `1 − e^(−Δ/T)`. Bitcoin: `T` = 600 s, under 1% stale. Ethereum
PoW: `T` ≈ 13 s, ~7% stale, paid for as uncles. Kaspa: 1–10 blocks/s only by using a DAG (GHOSTDAG).

- At `T` = 1 s with `Δ` ≈ 300 ms (about the best a global network does for a header plus its transaction list)
  roughly a quarter of blocks collide; if a recipient must first fetch transactions it lacks, each with its
  signature, `Δ` is larger and more do. The maturity delay (6.2) is what keeps fetches off the relay path.
- A high stale rate wastes honest work: colliding honest blocks are orphaned while a private attacker chain loses
  nothing, so the attacker outpaces the honest chain below half the hash power (about 46% at `Δ/T` = 0.3, 38% at
  `Δ/T` = 1). It also makes reorgs of depth 2–3 routine (each one a revert and apply, 7.1), makes first-seen ties
  ordinary, and puts timestamps at the granularity of clock skew. It buys user latency, not throughput.
- Recommendation: on a longest-chain PoW, `T` around 10 s, which keeps the stale rate in the low percent with this
  relay design. If 1-s blocks are a requirement, that is a consensus change (a DAG; reference: rusty-kaspa), not a
  parameter. Decide together with the maturity delay.

---

## 8. Fast sync

A node that joins late reaches the tip by verifying proofs in place of the signatures of the transactions
they cover; a transaction no proof covers it fetches whole and verifies by its signatures (8.2). Everything
else it does unchanged: headers, stateless validation, execution. A block is valid by 4.1 alone; a proof is
one more way for a node to check the Authorization rule of blocks it already has. A node that verified blocks
by their signatures may replace those signatures with records once a chain proof covers them (8.7).

A prover proves which keys signed each transaction and folds everything into one **chain proof**, kept at
regular **checkpoints**. A node fetches transactions without signatures, and a few bits per transaction that
say which of the account's keys signed. It executes one checkpoint interval in memory, derives from its own
state what the proof must say, and commits the interval only if the checkpoint verifies.

**Not built yet**, beside what a part below says is not: the prover (8.9) reports no metrics.

### 8.1 The proof

For every **entry**, the proof states that a key with that hash signed that transaction. The key hash is the one
the state stores in an account's definition (4.2).

```
entry         tx_hash (32 bytes), key_hash (32 bytes); one per signature
leaf output   H("SNPQ/AUTHORIZATION-LIST/v0", SIGNATURES_PER_LEAF entries)
fold output   BLAKE2s(circuit_hash_left ‖ output_left ‖ circuit_hash_right ‖ output_right)
```

- **A leaf** verifies `SIGNATURES_PER_LEAF` signatures; **a leaf fold** verifies two leaf proofs; **a fold**
  verifies two proofs of either fold. The two folds have one layout, so any two of their proofs fold, and the
  result has the size of one. A leaf may have a larger layout than the folds, since a fold's rows grow little
  with the size of the proofs it verifies. A list is cut, in order, into leaves; the last leaf is filled by
  repeating the last entry. The leaf fold folds the leaves two by two, left to right, a last leaf with itself;
  the fold then folds those two by two, left to right, layer by layer, and a last node without a partner moves
  up a layer. A single leaf fold folds with itself, so the root is always a proof of the fold.
- **Keys and signatures stay with the prover.** The one public output is the root's digest. A signature signs
  the body's hash, which is `tx_hash`, so the proof never sees a body.
- **Entries are never sent.** A node derives them from the block: the transaction hash and the hashes of the public keys in
  its transaction list (item 35). A covered record must have the bits of those keys under the configs in
  force at the transaction's point in its block (8.3, item 34).
- **Not a proof of execution.** This one proves which keys signed, and names no header and no state.
- **SHA-256 compression.** The circuit library constrains one 64-byte
  block at a time and returns the next eight chaining words. The caller
  supplies the padding and big-endian words. The authorization proof formats
  below do not yet use this primitive.
- **Format.** A one-byte tag fixes the circuit and its parameters, and a node accepts only its network's. Tag 0
  is the standard format (`AuthorizationProofConfig::STANDARD`: 99 signatures per leaf, the most its 2^25-row
  trace holds, under folds on a 2^23-row trace, FRI at blowup 2 with 153 queries and 27 bits of grinding:
  103.5 bits in the query phase in the Johnson radius regime, 0.5 bit a query; the commit phase is to gain 24
  bits of grinding once the proving dependency offers it). It proves SLH-BLAKE2s-128s signatures, the scheme
  of the circuit. Tag 255 (`crates/starknet-pq-proof-verifier`) is an insecure test format (one signature per
  leaf, folds of a smaller layout than the leaf's, 4 queries) that proves in seconds on a laptop, for tests
  and local runs only.
- **Signature circuit.** The library checks both BLAKE2s parameter sets and SLH-DSA-SHA2-128s.
  The builder fixes the hash suite, parameters and signature length. Both 128s circuits use
  30 digest bytes. BLAKE2s-128f uses 34 bytes from two MGF1 blocks. SHA2-128s uses MGF1 even
  for its first digest block. Its tree hashes reuse the padded public seed and encode each
  address in 22 bytes. The proof formats above still use only SLH-BLAKE2s-128s.
- **Costs** under the standard format, measured with `authorization_proof_cost` on an e2-standard-32 (Intel at
  2.2 GHz), the machine the devnet's workers run on:
  - a proof is 1,185,676 bytes whatever it covers, against 7,856 bytes per signature, so it is smaller than
    the signatures it covers from 151 of them; `MAX_AUTHORIZATION_PROOF_BYTES` is 2 MiB;
  - verifying one takes about 0.95 s;
  - proving 99 signatures (a leaf, its leaf fold and the root) takes about 106 s and 198 (two leaves) about
    165 s, so a leaf takes about 59 s and a leaf fold with a fold about 47 s, about 24 s each, after a setup
    of about 33 s, with about 93 GiB of memory at the peak whatever the list (91.1 to 93.0 GiB for 22, 99 and
    198 signatures). A leaf is padded to its trace whatever it holds (22 signatures take 104 s), so a tree of
    full leaves costs a worker about 0.84 s per signature. At 22 signatures a leaf, on one 2^23-row layout,
    the same machine took about 55 s for 22 and 73 s for 44 (a leaf 17 s, a fold 19 s), about 1.65 s per
    signature, in 31.5 GiB.

### 8.2 Records

A **record** is what a node needs beyond the block and its own state: which keys signed.

```
record   one per transaction, in block order
         covered        whether the proof covers this transaction
         owner_keys     one bit per key of the account's config in force, set if that key signed;
                        empty for a recovery, which the guardian signs alone
         custody_keys   the same for the guardian's config in force; empty when the owner signs alone
```

- A record is a byte or two, three when the guardian signs. It replaces about 7.9 KB per signature, and it is all a
  node keeps per transaction for authorization.
- **Encoding.** One byte, then the key bits it says follow, a byte each, bit `i` for the key at index `i` of
  the definition's key hashes (a definition has at most 8 keys):

  | First byte | Then | Meaning |
  |---|---|---|
  | 0 | nothing | not covered |
  | 1 | `owner_keys` | covered, signed by the account's keys alone |
  | 2 | `owner_keys`, `custody_keys` | covered, signed with the guardian: co-signed, or by the guardian alone, a recovery, whose `owner_keys` are empty |

  Any other first byte is refused, and so is a record of tag 2 with no custody bit, which is the record of
  one the owner signs alone. A bit past the definition's last key names no key: such a record is invalid, and its
  checkpoint fails.
- A transaction is **covered** only if every one of its signatures is of a scheme the circuit verifies.
  Otherwise it is fetched whole and its signatures verified.

### 8.3 Authorization, by account definition

For each covered transaction, as it executes under the keys its block's transaction list names (item 35):

1. Find the account (table below) and take its config in force at the block's timestamp from the state
   (item 31).
2. If an action's body names the signer set `owner` or `both`, each listed owner key is a key of that config,
   and at least `threshold` are listed. If it names `guardian`, a recovery, none is listed.
3. If the body names `both` or `guardian`, the listed custody keys meet the threshold of the account at
   `guardian`. If it names `owner`, none is listed.
4. The record must have the bits of the listed keys under those configs (`check_record`); one with other
   bits is `NotTheListedKeys`, the listing's fault (8.4).
5. Emit one entry per listed key: the transaction hash with that key's hash, owner keys first, in the
   definition's order.

| Kind | Account | Bits expected |
|---|---|---|
| Action | The body's `sender` | Owner when the signer set is `owner` or `both`, custody when it is `both` or `guardian` |

- The entries are what the proof must cover: the keys the list names. A record that names other keys is
  refused before its proof is checked (8.4), and a proof that is not of those entries does not verify (8.5).
- **A config change** is authorized by the config in force at its request. Transactions take their keys from
  the new one from the first block at which the change is due.
- **A delayed transfer** is authorized when its request is included. Its release is no transaction: the
  release phase of a block pays it, and has no record and no bits.

### 8.4 Ranges, chain proofs and checkpoints

- **A range** is a run of consecutive blocks, the prover's unit of work: workers prove ranges in parallel. It
  closes at `RANGE_MAX_SIGNATURES` or `RANGE_MAX_BLOCKS`, once its blocks are `RANGE_DEPTH` deep. Ranges chain
  from genesis: each starts where the previous one ended. **Every range has at least one entry**: a proof
  needs one (8.1), so a prover closes no range without a signature, and a range of empty
  blocks stays open past `RANGE_MAX_BLOCKS` until a signature comes. A node refuses a listed range with no
  entry. Empty blocks need no proof, so the proven chain's end waits through an idle stretch at no cost.
- **The chain proof** covers every range from genesis to some range end. The prover folds each range's proof
  onto it as soon as the range is proven. A range's own proof is never sent to a node or stored by one.
- **A checkpoint** is a chain proof that is kept: the last range end that keeps the interval since the
  checkpoint before it within `CHECKPOINT_ENTRIES`. So an interval holds no more
  entries than that, and a node refuses a reply with more (8.5); the one exception is a node that a reorg
  left with no chain proof to keep at an interval's end (8.11). The chain proof at a range end becomes a
  checkpoint when the next range is proven and would not fit the interval; until then it is the latest chain
  proof. The caps on the ranges and the records of one reply (8.5) end an interval the same way. A node
  applies the rule each time its proven chain is extended, to the chain proof it then replaces: it holds a
  chain proof only where a listing it was given ended, so its checkpoints are among those range ends. A
  prover gives its node a listing of one range each time it proves one, so the checkpoints of a prover's node
  are exactly the rule's. A node given a
  listing of several ranges keeps the proof it held before the listing if the listing does not fit that
  interval, and no proof inside the listing, where it has none; a listing is at most one interval, so the
  interval it then starts fits a reply too. Every node
  keeps all the checkpoints, the latest chain proof, and a 32-byte digest of each range since the checkpoint
  before the last (one checkpoint further than the ranges since the last, for 8.6).

```
output(chain proof at range n) = fold(output(chain proof at range n-1), digest(range n))
```

A node that verified one checkpoint keeps its 32-byte output, and checks the next from that and the entries in
between. It never goes back to genesis.

**Stored** (5.1). A range is `proven_ranges[after] = (last, last_height, num_entries, digest or none)`. A chain proof
is `(format, last, last_height, output, proof bytes)`: each checkpoint in `checkpoints[last_height]`, and the
latest one in a row of its own, replaced as the chain proof advances. The records of a block's transactions
(8.2) are `block_records[block_hash]`, in block order. On disk every write of these is synced: they are
written with the state they authorize (8.5 step 6) and dropped with the blocks they cover (8.6). A range's
row holds its digest or none: when a chain proof becomes a checkpoint, the ranges up to the checkpoint that
was last until then lose theirs, in the same write.

**Extending the proven chain** (`Node::extend_proven_chain`). A node extends its proven chain by a
listing (8.5) whose first range starts where that chain ends, over blocks of its current chain that it
already holds: what a prover gives its own node, range by range (8.9). It takes nothing on trust:

- The proven chain must end on the current chain: once a reorg reverted that end, no listing extends it until
  the reverted ranges are dropped (8.6). Each range must end at a block of the current chain above the range
  before it, and list one record per transaction of its blocks.
- It derives the entries from the records and the keys each block's transaction list names (item 35),
  whatever copy of a transaction it holds. A covered record must have the bits executing the block found
  for those keys under the configs in force at the transaction's point (`block_signer_keys`, item 34); one
  with other bits is refused (`ExtendProvenChainError::NotTheListedKeys`), as the listing's fault: the
  header commits to the list, so a record of other keys is not the block's.
  A record that says not covered needs the signature the node holds: a transaction held as its body alone
  must be covered.
- A range with no entry, and a listing of more than `CHECKPOINT_ENTRIES` entries, are refused.
- It folds each range's digest onto the output its proven chain ends with: that of its latest chain proof,
  or, when that proof does not end there (8.6), its last checkpoint's with the digests of the ranges after it.
- The proof must verify for the result, under the node's verifier (8.8) and in its format. Then one write
  holds the ranges with their digests, the records, the new chain proof, and the checkpoint if the replaced
  chain proof becomes one. A refused listing writes nothing.
- No signature is dropped here: the node verified these transactions itself. A node set to replace them does
  so later (8.7).

**The verdict comes later.** Verifying a proof is the slowest step of taking a listing and the only one
that reads nothing of the node, so the node does not do it while it handles an event: every other peer would
wait for it. Everything before the proof is checked when the listing arrives. The node then keeps what it
derived, asks for the proof to be verified with the output it computed (`Action::VerifyProof`: the service
runs the verifier on a thread of its own), and goes on. When it is told the verdict (`Node::proof_verified`)
it writes, if its chain is still the one the listing was derived on:

- The proven chain must not have changed since (another listing extended it, a reorg cut it, a prover took it
  back to a checkpoint), and each range must still end on the current chain. Otherwise nothing is written, at
  no cost to whoever sent the listing: its proof verified.
- A proof that does not verify disconnects the peer that sent it, if it is still connected. A peer that left
  meanwhile changes nothing else: a listing whose proof verifies is written whoever sent it.
- While a listing waits for its verdict the node asks nobody for proven ranges, so at most one listing of a
  peer over blocks the node holds is being verified at a time. The sync of an interval (8.5) is not held back
  by it and has a proof of its own, one at a time, so at most two peers' proofs are being verified at once. If
  one is written first, the other is not: the proven chain changed under it. A prover's own node may be given
  a listing before the last one's verdict.
- The wait has no deadline: no peer owes anything. A node that stops before the verdict wrote nothing, and
  asks again when it starts.

The node keeps in memory where its proven chain ends and the size of the interval since its last checkpoint,
and rebuilds both from its rows at a start.

Checkpoints exist because a chain proof is all or nothing: without them a node would hold the whole chain
before it could verify anything. The interval between two is how much a node holds in memory before it knows
the signatures were there.

| `CHECKPOINT_ENTRIES` | Signatures held in memory before the proof verifies | Bytes kept per signature, record and proof |
|---|---|---|
| 16,384 | 16,384 | About 13 |
| 262,144 | 262,144 | About 3 |
| 1,048,576 | 1,048,576 | About 2 |

Records are one to three bytes, so the data in an interval is not what limits it. A small interval costs storage: at
16,384 the checkpoint proofs are most of what a node keeps. A large one costs memory and work: a node
executes the whole interval and holds it, with the state it reaches, in memory until its proof verifies, and
loses it to a bad reply or a crash. The design takes 262,144, to
be tuned once execution speed is measured. An interval is one reply, so no listing spans replies.

### 8.5 Sync

| Request | Reply |
|---|---|
| `GetProvenRanges(after)` | The range ends and records from `after` to the replier's next checkpoint, or to its latest chain proof if none lies ahead; and that proof |
| `GetBodies(tx hashes)` | Covered transactions, without signatures (8.7) |

**The reply** is nothing, or a listing:

- each range, in chain order, as its last block's hash and the records of the transactions of its blocks, in
  chain order and block order. A range starts after the one listed before it, the first after `after`. The asker
  holds the blocks' transaction lists (step 2), so it knows which record is which transaction's;
- the proof's format tag and its bytes. The proof ends at the last range listed.

A listing holds at least one range and a proof, which is never empty, at most `MAX_PROVEN_RANGES_PER_REPLY` = 8,192
ranges and `MAX_RECORDS_PER_REPLY` = 524,288 records over all of them, twice `CHECKPOINT_ENTRIES` (values
*provisional*, 8.11): a transaction may add no entry, so the entries do not bound the records, and the cap on
ranges is far under the one range per entry that the entries allow. At its largest a reply is about 2.1 MB. It is a bulk message.

**Serving.** A node answers from its storage (5.1):

- `after` must be a block of its current chain. The listing ends at the first checkpoint past `after`, or at
  its latest chain proof if no checkpoint lies ahead and that proof ends past `after`.
- It follows the ranges from the one keyed by `after` until one ends where that proof ends. Each must go
  forward on the current chain and none may pass the proof's end; every block on the way must have its
  records.
- If any of that fails, or the listing would pass a cap, it answers nothing: a partial listing would carry a
  proof that does not end where the ranges do. No penalty either way.
- A request costs the replier at most the reads of one reply. Requests are not limited per peer yet.
- A `ProvenRanges` reply nobody asked for is ignored.

**Asking, for blocks the node holds.** A node with a verifier (8.8) keeps its proven chain up with
what its peers list, over blocks it already holds and verified by their signatures:

- **When.** On a tick, if it is synced (3.7), holds blocks past its proven chain's end, and waits for no such
  reply: it sends `GetProvenRanges(after)` to one peer, with `after` the end of its proven chain. One request
  at a time.
- **Whom.** The peer asked longest ago, the lowest ID among equals, and not before
  `PROVEN_RANGES_ASK_INTERVAL` has passed since it, or any peer at its address, was last asked: a peer that
  reconnects is a new peer to the node, and waits like one that stayed. A peer whose listing extended the proven chain is asked again at once, itself and
  before any other: a reply is one interval, and more may follow. A peer that let a request pass its deadline
  is not asked again until its answer comes or it reconnects: a reply names no request, so a second request
  to it could be answered by the first one's listing.
- **The reply.** The listing extends the proven chain if it holds (8.4): the node derives the entries from its
  own blocks, and takes nothing on trust. Its proof is verified off the event loop, and the listing is written
  with the verdict (8.4, "The verdict comes later"). A listing that is wrong whoever reads it disconnects its sender: a
  proof of another format, a wrong number of records, a range with no entry,
  more than `CHECKPOINT_ENTRIES` entries, a record that names other keys than the block's list names for its
  transaction (8.4), or a proof that does not verify. One the node cannot take for a reason of its own costs
  nothing: the listed blocks are not on its chain (the peer may be ahead, or on another branch), its proven
  chain moved since it asked, or it lacks a signature or a digest. A reply that lists nothing costs nothing
  either.
- **No answer.** After `PROOF_REQUEST_TIMEOUT` the node gives the request up, with no penalty, and asks
  another peer. The reply that comes later is ignored, whatever it lists, and the peer can then be asked
  again. A request to a peer that left is forgotten with it.
- The node keeps the signatures of these blocks, which it verified itself, unless it is set to replace
  them (8.7).
- **A node of the devnet** has the verifier of the standard format unless it is started with
  `--insecure-test-proofs` or `--no-proofs`, so it asks. A miner has none.

**Syncing an interval** (`interval_sync`), for blocks the node does not hold yet.

1. Ask for the ranges after the node's last. The listing names the block the interval ends at.
2. Fetch and validate the headers up to that block and each block's transaction list (section 3). There must
   be one record per transaction of each block, and at most `CHECKPOINT_ENTRIES` entries, and at least one in
   each range.
3. Fetch covered transactions as bodies, each of which must hash to the transaction hash its block's list names, and the rest whole.
4. Execute the interval's blocks in memory, running the authorization check (8.3) and collecting the entries.
   Nothing is written, relayed or served.
5. Fold the entries into range digests onto the output the node holds, and verify the reply's proof.
6. It verifies: write the interval's state, its records and the proof in one write. It fails: discard the
   interval, disconnect the peer that sent the reply, and ask another. With no peer left, fetch the signatures.

(The implementation design lists the headers before the ranges. The code asks for the ranges first, so that
it fetches the headers of one interval and no more; what a node accepts is the same.)

(A second departure: the code verifies the proof of step 5 off the event loop, and writes when the verdict
comes. A proof takes about a second to verify (8.1), during which the event loop serves no peer if it
verifies there. Whether a block's records hold depends on the state before it, since their bits must name
the listed keys under the configs in force (8.3), so the blocks are executed first, as the steps say, and
the state they reach is kept in memory until the verdict. The rules a block must meet whatever the state
(4.1) are checked as each block is executed: an interval with a block that breaks one is not taken, and no
proof is verified for it.)

- A peer cannot invent transactions: the blocks are on the validated header chain and the bodies hash to the
  hashes the headers commit to. For one interval, in memory, the node takes only the signatures on trust.
- The peer that sent the records sent the proof, so a failure is that peer's.
- A peer that does not answer holds the sync back for `INTERVAL_REPLY_TIMEOUT`, once; the next peer is then
  asked.

In the code:

- **When.** A peer's `Handshake` claims more work than the node holds (2.1 step 3). If the node has a verifier
  and its proven chain ends at its tip, as for a new node at genesis or one that has synced every block so far
  from proofs, it asks that peer for the ranges after its tip, in place of headers. Otherwise it syncs by
  signatures (section 3), and asks for ranges once it is synced, over the blocks it then holds (above).
- **The order.** The listing first, since it names the block the interval ends at; then the headers up to that
  block (`GetHeaders` with it as `stop_hash`, a further page only after a full one), each held to the rules
  of a synced header (3.5);
  then each block's transaction list, held to the header's commitment (2.5); then the transactions, a covered
  one as its body (`GetBodies`) and another whole by its entry (`GetListedTxs`, item 35), the copy signed by
  the keys its block lists, at most 512 of each awaited at once. A transaction the node already holds is
  not asked for (one fetched whole only when the node holds that copy), and an interval whose transactions it all holds is
  complete once their lists are in. The blocks of a range name as many transactions as the range has
  records: with more, or with fewer once the list of its last block is in, the peer is disconnected, and no
  more hashes are held. All of it comes from the peer that
  sent the listing, and is held in memory. A reply that brings nothing the node waits for does not move the
  deadline of what it does wait for.
- **Executing, verifying and committing.** With every transaction held, the node applies the blocks in order
  to a copy of its state that lives in memory, each block reading the rows the ones before it wrote. Each
  transaction executes under the keys its block's list names, which the header commits to, a covered body
  and a copy fetched whole alike; a block that fails, on those keys or on another rule, is not taken, and
  the sync by signatures judges it. It derives the entries of each range from what executing found: the
  bits of the listed keys under the configs in force at the transaction's point. A covered record that has
  other bits is the peer's fault (`NotTheListedKeys`), not the block's: it is not the block's record. It folds the digests
  onto the output its proven chain ends with, and asks for the proof to be verified with the result, off the
  event loop (8.4, "The verdict comes later"), keeping the blocks and the state they reach in memory. Until
  the verdict the sync waits, with no deadline, and needs nothing more of the peer: if the peer leaves, the
  interval is still committed when its proof verifies. With the verdict, if the node's tip and proven chain
  are still where the interval starts, one write holds every block with its AuxPoW and transaction list, each
  covered transaction as a `txs` row of its body alone and each other with its signature, the state rows
  with each block's undo record and its `block_signer_keys`, `block_releases` and `transfer_status` rows, the tip, the ranges with their digests,
  the records, and the proof (with a
  checkpoint by the rule of 8.4). A transaction the node already held with signatures, in a row or in memory,
  is written with them if they are of the keys execution read, those its block's entry names.
  The `tx_hash` covers the body alone, so a copy held may be signed by other keys of the account: the body is
  then written alone with the entry's keys, in place of the copy, so that what the node stores, serves and
  extends its proven chain over agrees with its records. The blocks can be undone like any other (4.6), and
  a reorg drops their ranges (8.6).
- **One at a time.** While an interval is being synced the node is not synced (3.7), so it produces no
  block, and a peer that claims more work meanwhile is not synced from yet: those peers are asked when the
  interval ends. A peer that announces a block on headers the node does not hold is not synced from yet
  either, and is asked then too, whatever work it claimed: a sync started now would move the tip the interval
  starts at, and the interval, fetched for minutes on a long chain, would be discarded at its verdict.
  No interval starts while a sync by signatures is under way with any peer, since that sync moves the tip the
  interval would start at; such a peer is synced from by signatures too. The interval's peer is asked for no
  headers but the interval's. After an interval the same
  peer is asked for the next while it holds more work than the node, or announced a block meanwhile.
- **Another peer before signatures.** A peer that gives no interval starting at the tip declines it, with no
  penalty: it lists nothing, not in time, or an interval the node does not take (the first and last rows
  below). The next peer that holds more work, or announced a block, and has not declined is then asked, in
  the order of the peer IDs, while the peers that declined wait. Only once every such peer has declined does
  the node sync by signatures, from all of them. A decline holds for the tip the interval started at, while it is
  the tip: one that moves forgets them all, and a sync that ends after the tip moved off its start records none. A peer disconnected for a fault (the other rows) is gone, and the next is asked the same
  way. So a node syncs by signatures only when no peer gives it an interval, or once it has started
  `MAX_INTERVAL_SYNCS_PER_TIP` syncs of an interval at one tip, however each ended: a peer that connects
  again and again, claiming more work, holds the sync by signatures back for that many syncs at most.
- **What ends it.**

  | What happens | The node |
  |---|---|
  | The peer lists nothing, or not within `INTERVAL_REPLY_TIMEOUT` | Asks the next peer, by signatures once every peer declined ("Another peer before signatures"). No penalty |
  | A proof of another format; a wrong number of records; a record the account cannot have; a range with no entry; more than `CHECKPOINT_ENTRIES` entries; a proof that does not verify | Discards the interval and disconnects the peer |
  | A header, a transaction list or a transaction that breaks the rule a synced one is held to | The penalty of that rule (4.8): disconnects, or bans for an invalid signature |
  | The peer stops answering after its listing (`INTERVAL_REPLY_TIMEOUT` for each reply) | Disconnects it, as a peer that owes a sync reply (3.7), and asks the next peer |
  | The peer's headers stop short of the listing's end; it no longer holds a listed block or transaction; the interval has more than `MAX_INTERVAL_BLOCKS` blocks; a block of it breaks a rule of validity; the node's tip moved meanwhile | Discards the interval: the peer declines it, and the sync by signatures, once no peer gives an interval, judges the block. No penalty |

  In every case nothing of the interval was written.

### 8.6 Reorgs

- A reorg below the end of a range drops that range and every range after it.
- The node keeps the ranges below the fork: their digests still hold. It asks for the ranges after the fork,
  executes the new blocks to derive their entries, and verifies the new chain proof from the last checkpoint's
  output, the kept digests and the new ones. So a reorg costs the reverted ranges, whatever the checkpoint
  interval.
- A reorg below the last checkpoint falls back to the checkpoint before it: a node keeps the digests of the
  ranges since that one from when the last checkpoint is made (8.4), so it verifies the new chain proof from
  there. A reorg below that checkpoint too falls back to signatures for the reverted blocks.
- The prover keeps every signature, and the chain proof at every range end of the last `PROVER_REORG_DEPTH`
  blocks, and at the last range end at or before them: a range can be longer than that
  depth, and this way a fork within it always has a range end to resume from. It resumes from the range end
  before the fork and proves only the reverted ranges again. A deeper fork resumes from the last checkpoint
  below it.

**In the node.** The write that disconnects a block (E5) also drops what the block takes of the
proven chain, so the rows never name a reverted block:

- A block above the proven chain's end takes nothing.
- Otherwise the range that holds the block goes, with every range after it and the records of their blocks;
  so do the latest chain proof and every checkpoint that ends at or above the block. The records of a dropped
  range's blocks below the fork go with it: the next listing over them writes them again.
- The ranges below stay while the node can still compute the output at their end: each must have its digest.
  A range loses its digest when the second checkpoint after it is made (8.4), and a reorg that drops that
  checkpoint does not give the digest back. So the proven chain goes back to the last checkpoint left, or to
  genesis, whenever a range between that checkpoint and the fork has no digest: when one reorg drops the last
  two checkpoints, and also when a second reorg, before a new checkpoint is made, forks below the checkpoint
  the first one left last. The node keeps its blocks and their state, which it verified, and only lists less
  until a listing extends its proven chain again.
- After the drop the proven chain may end at a range with no chain proof at its end. The next listing folds
  onto the last checkpoint's output and the digests kept since (8.4); until then the node lists its proven
  chain up to that checkpoint only.

**In the prover** (built: `chain_proof_window`). It holds the chain proofs in memory, and forgets those below
the window each time its node keeps a range's listing, by the tip as it is then. When its node's proven chain goes back, it drops its ranges and the proofs above
the new end:

- If it holds the proof at that end, it folds the next range onto it.
- Otherwise it reads the proof from its node, if the node holds one there: its latest chain proof, which is
  the case after a start, or its last checkpoint, when a reorg took the proven chain back to it. The window
  then holds that proof alone.
- Otherwise neither holds one: the proven chain ends at a range end past the node's last checkpoint whose
  proof the prover does not hold: after a fork below everything in its window, a reorg soon after a start, or
  a start after such a reorg.
  The prover has its node take the proven chain back to its last checkpoint, or to genesis without one
  (`rewind_proven_chain_to_last_checkpoint`), reads that checkpoint's proof as above, and proves the ranges
  after it again: an interval at most, unless an earlier reorg left that interval longer (8.11).

The window is not kept across a restart (8.11), and a proof read from the node replaces what it held: it
holds the proof the prover last read from its node, and those it made since.

### 8.7 What a node keeps and serves

- Per covered transaction, a record of two or three bytes. Per signature, under a byte of checkpoint proof. That is
  in place of about 7.9 KB of signature: the body of a one-payment transaction is 133 bytes.
- It serves bodies, records and checkpoints, so every node can serve a full sync of the proven chain.
- It cannot serve signatures it never held or has replaced. Uncovered transactions and the newest blocks need a
  peer that kept them.

**Replacing signatures** (`NodeConfig::replace_proven_signatures`, `spq-devnet --replace-signatures`). A node
that verified blocks by their signatures may, once its proven chain covers them (8.4, 8.5), hold each covered
transaction as its body alone, marked with the block its range starts after, as if it had synced it from
proofs.

- On each tick the node goes through its proven chain from the range end it last reached, genesis after a
  start, a range at a time: one write per tick replaces the signatures of the covered transactions it holds
  with them, and a tick stops past the range in which it read the records of
  `REPLACE_SIGNATURES_TXS_PER_TICK` transactions. So a node set to replace them later does so for the blocks
  proven before, and every start reads the proven chain's records again. A reorg or a rewind that cuts the
  proven chain back before that range end takes it back to the new end.
- Each body alone is written with the keys its block's transaction list names (`proven_signers`, item 35),
  the keys its record covers, whatever copy the row held: the `tx_hash` covers the body alone, so the row may
  have held a copy signed by other keys of the account.
- Replacing is each node's choice, not a rule of the network: its blocks and state are the same either way.
  It is off unless set. A prover's node never replaces: after a reorg its prover proves the ranges since a
  checkpoint again, from the signatures of blocks still on the chain (8.6), so `spq-prover prove` refuses
  the flag.
- A transaction the proof does not cover, and every one past the proven chain's end, keeps its signature.
- Ranges close `RANGE_DEPTH` blocks deep, so only a deeper reorg reverts a transaction whose signature was
  replaced. The node does not return it to its pool (a row of a body alone is never pooled); a peer that kept
  the signature, or its sender, announces it again, and a copy whose signature verifies replaces the row.
- A node that syncs by signatures (section 3) is answered `NotFound` for such a transaction and asks the
  block's other announcers, if it has any. A node with no verifier needs a peer that
  kept the signatures (8.11).
- On disk the signatures' pages are reused by the rows written after them; the database file does not
  shrink.

**Bodies.**

| RPC | Response |
|---|---|
| `GetBodies(List[tx_hash])` | `Bodies(List[body])` + `NotFound(List[tx_hash])` |

- At most `MAX_TX_HASHES_PER_REQUEST` hashes per request, as `GetTxs`, so a reply is at most 32 bodies of
  `MAX_TX_BODY_BYTES` each. The reply is a bulk message.
- **Any node serves bodies:** the body of every transaction it holds, in `txs` (with or without its
  authorization), in `held_for_pending` or in `waiting`. A body is public, and the requester checks it by its
  hash, which is the `tx_hash` it asked for.
- **A `txs` row may hold the body alone** (5.1), with no authorization. Such a row is:
  - served as a body (`GetBodies`), not as a transaction (2.3): the node verified no signature of it;
  - not pooled. Once no pending block lists it and no block of the current chain includes it, it does not
    count as held for announcements and requests: the node fetches an announced copy, and a copy whose
    signature verifies, fetched so or submitted locally, replaces the row and is placed like any verified
    transaction (E1);
  - otherwise used as any other row: the block rules and execution read bodies only.
- **Asking.** A node asks with `GetBodies` for the covered transactions of the interval it syncs
  (8.5 step 3) that it does not already hold in any form. It writes each one it holds no copy of signed by the
  keys its block's list names as a row that holds the body alone, with those keys, marked with the block its
  range starts after, in place of any row of other keys; one it holds signed by those keys is written with
  its signatures (8.5). A `Bodies` reply it does not wait for is ignored.
- A file of another format version is refused before anything in it is created or deleted, so no row is
  migrated. During development the format marker stays at version 1. Incompatible
  table layouts also fail at open. Start with a fresh data directory after a layout change.

### 8.8 A verifier in every node

The prover builds on a nightly toolchain and nodes on stable, so the verifier must not need the prover's code.
It needs six values per proof format: the fold circuit's preprocessed root, the three circuit hashes, the column
sizes and the proof-system configuration. They are pinned as constants in the node, keyed by the format tag, and
a test on the prover's side checks that the circuits still give them. The verifier then depends only on the
proving library's verifier crates, which build on stable.

In the code (`starknet-pq-proof-verifier`):

- **The config of a format** (`ProofFormat::config`) holds the column sizes, as the rows the leaf and the
  two folds are padded to, and the FRI parameters. The layout of a proof and its commitment config follow from them, by the
  proving library's own function, so they are not pinned a second time.
- **The keys of a format** (`ProofFormat::circuit_keys`) are four hashes: the leaf circuit's, the leaf fold
  circuit's, the fold circuit's and the fold circuit's preprocessed root. Only building the circuits gives them.
  `test_the_pinned_insecure_test_keys_are_those_of_its_circuits` and
  `test_the_pinned_standard_keys_are_those_of_its_circuits`, in the prover workspace, build each format's
  circuits and compare. The standard one takes about 19 GB, more than a CI runner has, so it is ignored, and
  whoever changes a circuit, a config or the proving revision runs it (`--run-ignored all`). A change to a circuit, to a config or to the proving revision changes the keys: that
  is a new format, unless no network runs the old one.
- **One revision.** The stable workspace and the prover workspace name the proving repo at the same revision,
  each in its `Cargo.toml`.
- **A proof of the prover, checked on stable.** A proof of two signatures under the insecure test format is
  committed with the crate. Its tests verify it with the pinned keys, and refuse it for other entries, with
  changed bytes and under the standard format; a test of the prover workspace checks that the prover still
  makes those bytes.

### 8.9 The prover

A prover is a node that does not mine. It follows the chain, proves ranges and keeps the chain proof. It is not a
protocol role: it is trusted by no one, and any node may run one.

- **Closing a range** (built: `range_policy`). The next range starts after the previous one's last block, or
  after genesis. It closes at the first block at least `RANGE_DEPTH` deep where it holds
  `RANGE_MAX_SIGNATURES` signatures, or holds a signature and spans `RANGE_MAX_BLOCKS` blocks. A range with
  no signature stays open however many blocks it spans, and the first block that brings one closes it (8.4). `RANGE_MAX_BLOCKS` is at most 1,024, and bounds a range only once it holds a signature: a range whose first
  signature comes later than that spans more blocks. Whatever the settings, a range holds at most 16,384
  signatures. This worker limit is independent of the peer transaction list limit. The first block must
  fit in an empty range even if all 8,192 entries carry both owner and guardian signatures.
- **Proving on several machines** (built: `spq-prover work`, `worker_pool`, `worker_protocol`). One proof
  hardly speeds up past 16 threads, so a prover gives its ranges to **proving workers**, each on a machine of
  its own. A worker has no node and no chain. It connects to the prover, proves the ranges it is given, one at
  a time, and sends each proof back; it also folds proofs the prover gives it into one.
  - The prover gives each closed range, as its signatures (each a transaction hash with a key and its
    signature), to the first worker that is free, and goes on with the ranges after it.
  - A worker whose connection fails, that breaks the protocol, or that stays silent past a range's deadline
    (10 minutes and 30 seconds per signature) loses the range to another worker. A worker on a machine that
    can be taken back therefore costs one range's work at most.
  - A range the prover no longer wants is cancelled on its worker, which stops at its next signature.
  - Nothing between a prover and its workers is authenticated or encrypted. Whoever takes a worker's proof
    verifies it, so a false worker can waste the prover's time and nothing else; it does see the signatures
    of the ranges it is given, which are public. A worker of another proof format is refused when it connects.
  - The prover's address for workers holds at most 64 connections, greeted or not: one past that is closed as
    it is accepted, so a flood there cannot take the file descriptors of the node beside it. A connection
    that does not greet within 30 seconds is closed, and so is a worker that waits 10 minutes for a job with
    nothing said: a worker dials again, so an honest one loses nothing. A job that a worker does not take off
    the wire within 60 seconds goes to another worker.
- **Following the chain** (built: `chain_prover`). The prover looks at its node's chain every second. It takes
  each block at least `RANGE_DEPTH` deep into the open range, reading the block's transactions with their
  signatures from the node, and gives each closed range to the workers, up to `--ranges-in-flight` at once (16 by default, at most 1,024).
  - **The chain proof.** The proofs come back in any order and are folded in chain order: the chain proof that
    ends at the first range is that range's proof, and each later range's proof is folded onto it by a
    worker, one fold per range. A fold goes ahead of the ranges that wait for a worker, and still waits
    for one to be free; the prover does not wait with it, and goes on watching the chain and taking blocks
    meanwhile. After each fold the prover gives its node a listing of that one range with the
    new chain proof (8.4). The node verifies it as it would a peer's, stores it, and decides by itself which
    chain proofs are checkpoints.
  - **The chain moving.** The ranges go on only from the end of the node's proven chain and on its current
    chain. When a reorg takes a block from under them, or the node refuses a listing because it no longer
    starts at the proven chain's end or a range of it no longer ends on the current chain, the prover drops
    every range it has, cancels them on the workers, and starts again from the end of the proven chain. A
    listing refused because the proven chain's end itself left the chain is the next case.
  - **The proven chain's end off the chain.** No listing extends a proven chain whose end a reorg reverted
    (8.4). The prover checks that end at every look: while it is not on the current chain the prover drops its
    ranges, reports the state once, and waits until the end is on the chain again or the node has dropped the
    reverted ranges (8.6).
  - **The records of a range.** A range is listed whole, one record per transaction, and a listing holds
    at most `MAX_RECORDS_PER_REPLY` records (8.5). A range that holds a signature closes before a block whose
    transactions would carry it past that. One that holds none cannot close (8.4): if its records with all the
    transactions of the next block, covered or not, are more than a listing holds, no listing can hold the
    range, and the prover stops with an error that names that block's height. On a network that accepts only
    the circuit's scheme every transaction is covered, so a range holds a signature from its first transaction
    and this cannot happen; on one that accepts others it can (Schemes, below).
  - **A range that fails.** The prover verifies each proof a worker returns, of a range or of a fold, before it
    uses it. A range that was not proven, or whose proof does not verify, is given to the workers again, and a
    fold that failed is tried again with the range's proof kept, each after 30 seconds. Either costs that one job:
    the ranges after it keep their proofs and wait their turn. A listing the node refuses for a reason other
    than the chain moving is a fault of the prover itself: logged, and every range started again after 30
    seconds.
  - **After a restart** the prover reads the chain proof to fold onto from its node, if the node holds one
    where its proven chain ends. After a reorg, and after a start where the node holds none there, it resumes
    from where the node's proven chain then ends: from the proof it holds there, or the one its node holds
    there, and otherwise from the node's last checkpoint, or from genesis without one (8.6).
  - **What it needs of its node.** The verifier of the prover's format (the prover gives it one), and every
    signature of the blocks it proves, of the copies their lists name (`Storage::block_copies`): a node that
    took a block on another prover's proof cannot prove past it, nor can one whose row of a transaction holds
    a copy signed by other keys than its block lists (item 35, *Open*), since a proof of that copy's
    signatures would not be of the block's entries. A chain proof the node already holds must be of the prover's
    format: one of another format, kept from a run under it, stops the prover with an error, since it cannot fold
    onto that proof.
  - **Schemes.** The network must accept the scheme the circuit verifies, SLH-BLAKE2s-128s; `spq-prover prove`
    refuses a network that does not, since no range would ever close. The network may accept others: a
    transaction with a signature of another scheme is not covered (8.2), so its record says so, the prover gives
    no worker its signatures and the proofs hold no entry of it, and a node keeps it whole and serves it whole.
    A range closes only once it holds a covered signature, so the proven chain trails the tip further while
    transactions of the circuit's scheme are rare, and a range that holds no covered signature stops the
    prover once its records with the next block's transactions are more than a listing holds
    (`RangeCannotBeListed`, as in "The records of a range" above).
  - The process: `spq-prover prove --workers-listen ADDR`, with `spq-devnet run`'s flags for its node. It
    proves nothing itself, so without a worker nothing is proven.
- **What a prover computes once** (built: `tree_circuits`, `stwo_backend`). Every proof of a circuit opens the
  same commitment to the circuit's fixed columns (its preprocessed trace: the wiring of its gates and the lookup
  tables). A prover makes it once for each of the three circuits when it starts, with the FFT twiddles of the
  largest one's trace size, which serve the smaller ones too, and each proof borrows them; the proofs are the
  same bytes as when each made its own.
  At the test format a proof takes 6 to 12% less time for it (on 4 cores: 2.45 s to 2.30 s
  a proof built for AVX2, 4.7 s to 4.1 s built for no target CPU). The three commitments are held as long as
  the prover; their size at the standard format is to be measured.
- **Building it for the machine's CPU.** The proving backend compiles its AVX2 and AVX-512 code only when the
  build's target has them. `prover/.cargo/config.toml` therefore builds x86-64 for `x86-64-v3` (AVX2): without a
  target CPU a proof takes 1.8 times as long (4.1 s against 2.30 s, same machine and format, both with the
  commitments kept). On a machine
  with AVX-512, `RUSTFLAGS="-C target-cpu=native"` takes a further fifth off (1.87 s), for a binary that runs
  only on such a CPU. An aarch64 build needs nothing.
- **Memory.** About 93 GiB to prove at the standard format, the same for any range (91.1 to 93.0 GiB at the
  peak for 22, 99 and 198 signatures, on an e2-standard-32), so a worker needs a machine of about 128 GB.

### 8.10 Parameters

```
CHECKPOINT_ENTRIES      most entries between two checkpoints, and in one reply       262,144
RANGE_DEPTH             blocks above a block before it enters a range                6
RANGE_MAX_SIGNATURES    signatures at which a range closes                           480
RANGE_MAX_BLOCKS        blocks at which a range closes                               360
PROVER_REORG_DEPTH      blocks back for which the prover keeps every chain proof     100
                        (and the last one at or before them), of the proof it last
                        read from its node and those it made since (8.11)
SIGNATURES_PER_LEAF     signatures one leaf verifies; fixed by the format tag        99
PROOF_REQUEST_TIMEOUT   how long a request for ranges over blocks the node holds     5 s
                        waits for its listing
INTERVAL_REPLY_TIMEOUT  how long each reply of an interval's sync may take, the      30 s
                        listing's included: a reply can be a bulk one, and one that
                        comes late loses the whole interval
PROVEN_RANGES_ASK_INTERVAL
                        how long before a node asks a peer, or another peer at its   10 s
                        address, for proven ranges again, after a reply that did not
                        extend its proven chain or none; after one that did, it asks
                        that peer again at once
MAX_INTERVAL_BLOCKS     most blocks of an interval a node syncs from proofs          16,384
MAX_INTERVAL_SYNCS_PER_TIP
                        most syncs of an interval a node starts at one tip, before   8
                        it syncs by signatures
```

The values are a starting point. `CHECKPOINT_ENTRIES` is a protocol value: a node refuses a reply with more.
The range and prover values are the prover's own and do not affect validity.

### 8.11 Open questions

- **Does Testnet v1 need more than sync from proofs**, such as sync without replay? That needs a state root and
  execution in the proof, which this design does not have (7.2).
- **Executing before verifying.** By the steps of 8.5 a node runs one interval in memory before its
  checkpoint verifies, and a bad reply costs that execution and one peer. The code does too, since the
  entries of a block depend on the state before it (8.5). Whether `CHECKPOINT_ENTRIES` bounds this well
  enough is to be measured. The execution of an interval, up to `MAX_INTERVAL_BLOCKS` blocks, still runs on the node's
  event loop.
- **When a definition change takes effect**, and what it does to delayed actions. The check follows the state
  as it is at each transaction.
- **Proving faster than the network fills blocks.** Ranges are proven in parallel, but folding is serial: one
  fold takes about 24 s at the standard format on the devnet's e2-standard-32 workers (8.1; 10.8 to 12.8 s
  onto the chain proof on the n2-standard-32 workers it had before) and each needs the one before, so the
  chain proof advances by at most one range per fold, about 20 signatures a second at the default range size
  of 480. A busier network needs larger ranges.
- **Several provers.** A chain proof belongs to one prover's cut into ranges, so a node cannot extend one
  prover's ranges with another's chain proof.
- **How a network moves from one proof format to the next.**
- **Wire caps on proof messages.** A reply holds at most `CHECKPOINT_ENTRIES` entries and one proof of at most
  `MAX_AUTHORIZATION_PROOF_BYTES` (2 MiB). The caps on its ranges and records (8.5) are provisional, and
  they bind the prover: an interval is one reply, so a prover must take a checkpoint before its ranges or its
  transactions pass them, whatever the entries count. A replier whose interval does not fit lists nothing.
- **Requests for ranges are not limited per peer.** Each costs the replier the reads of one reply.
- **What a range's row holds.** A stored range is 81 bytes without its digest, about 0.17 bytes per signature
  at 480 signatures a range, against the few bytes per signature the design aims at: the height and the number
  of entries can be derived, and a node that serves needs the range ends alone.
- **An interval a node cannot serve.** A node makes a checkpoint of the chain proof it replaces. After a reorg
  it may hold ranges past its last checkpoint with no chain proof at their end (8.6); if the ranges that follow
  do not fit that interval, the node has no proof to keep there, and the interval it ends up with is longer
  than one reply: it lists nothing from that checkpoint, and a node that asks it syncs from it by signatures (8.5).
- **The prover's chain proofs across a restart.** The prover keeps its window of chain proofs (8.6) in
  memory. A reorg below the proven chain's end soon after a restart, or a restart soon after such a reorg,
  therefore costs the ranges since the last checkpoint, not the reverted ones alone, unless the proven chain
  then ends at a checkpoint. Keeping the window on disk would avoid that.
- **A false worker that fails every job.** The pool gives a job to the first worker that is free, and a worker
  that answers at once that it cannot prove is free again at once: it can take each job before an honest
  worker asks for one. The prover gives a failed range to the workers again (8.9), so this costs time and no
  proof, which is what the design allows a false worker; bounding the time needs the pool to hold a worker's
  failures against it, or workers that are authenticated.
- **The bits of the blocks a node executed.** A node keeps them per block of its current chain
  (`block_signer_keys`, item 34), two bytes a transaction, for as long as the block's undo record. How far
  back both are kept is open (4.9); a node that dropped them could not extend its proven chain over those
  blocks without executing them again.
- **What a row that holds a body alone is marked with.** The storage marks it with a block hash, and holds
  beside it the keys its block's transaction list names (item 35), which say which block's copy it stands
  for; a block executes it under the keys its own list names. Fast sync
  writes the block the transaction's range starts after, which is the key of the range's row; nothing reads
  the mark beyond telling such a row from one with a signature. Whether it should name anything is open.
- **The blocks of an interval.** The entries bound an interval's transactions, and nothing bounds its blocks:
  a block without a covered transaction adds no entry. A node holds an interval's headers in memory until the
  proof verifies, so it syncs from proofs only an interval of at most `MAX_INTERVAL_BLOCKS` blocks, a value of
  the code and not of the design, and a longer one by signatures. A prover that kept its intervals under that
  many blocks would make every interval one a node can sync.
- **A node whose proven chain ends below its tip** cannot sync from proofs: an interval starts where the
  proven chain ends, and the node already holds the blocks after it. It syncs by signatures and extends its
  proven chain over the blocks it holds (8.5). So a node that fell back to signatures once stays on them until
  its proven chain has caught up with its tip.
- **Peers that kept signatures.** Nothing tells a node which of its peers replaced their signatures (8.7). A
  node that syncs by signatures, as a node with no verifier must, learns it from `NotFound` and can sync the
  proven blocks only from a peer that kept them. A network where nodes replace them needs nodes that keep
  them, as the prover's does, and a way to find those.
- **One peer for a whole interval.** The listing, headers, transaction lists and transactions all come from
  the peer that sent the listing. Fetching the bodies from several peers would be faster and would need the
  failure to stay attributable to the peer that sent the records and the proof.
