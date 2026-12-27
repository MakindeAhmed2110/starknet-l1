# 02 — Accounts & authorization

## Role

Separate **who logged in**, **who may trade**, and **who may move funds**.

Matching is off-chain, so orders need a fast signer. Custody is not. Deposits, withdrawals, forced exits, and changes to the exit address require the funds account. On the native path that account authorizes with Starknet L1 hash-based signatures.

A session key is a trading permission. It is not the account.

Settlement uses this split: the batch proof checks session signatures on orders, and custody movement waits for account authorization. See [10](./10-settlement-pq.md).

## Identity layers

```text
Login identity
  email / EVM / Solana / Starknet wallet / Privy
        │
        ▼
Funds account
  current rails: Starknet funds wallet
  native path: Starknet L1 account, hash-based authorization
        │
        ├── grants and revokes session keys
        ├── authorizes deposit, withdrawal, forced exit
        └── sets the withdrawal address
        │
        ▼
Trading account
  equity, positions, open orders, margin locks
        │
        ▼
Session key
  place, cancel, amend, inside the grant
```

| Layer | Holds | Signs |
| --- | --- | --- |
| **Login identity** | Access to the app | Login only. Not a custody signature |
| **Funds account** | Collateral before it is credited, and the exit path | Deposit, withdrawal, session grant, exit-address change, forced exit |
| **Trading account** | Settled equity, positions, rests | Nothing by itself. Actions arrive under a session or account authorization |
| **Session key** | A scoped trading permission | Orders, cancels, amends, cancel-all |
| **Guardian**, if the L1 account names one | Recovery of the L1 account | L1 recovery rules, not CircuitX order flow |

Login can be email or an external wallet. That login must not become the long-term custody key on the native path. Custody ends on the L1 account.

## Why session keys exist

Starknet L1 authorization is hash-based. This repository’s schemes include SLH-DSA-SHA2-128s and SLH-BLAKE2s. Those signatures are large, and verifying one on L1 for every place and cancel would dominate fees and latency.

So:

- The account signs rarely: grant a session, deposit, withdraw, recover, change the exit address.
- The session key signs often: orders and cancels.
- The matching proof checks those session signatures inside the batch. It does not ask L1 to verify a hash-based signature per order.

A session grant is itself authorized by the account. On current rails that is the funds wallet. On the native path that grant is an L1-authorized action, or a grant whose account signature the settlement path can verify. After the grant, order traffic stays off L1.

## Session grant

```text
SessionGrant {
  account_id
  session_pubkey
  markets[]            // empty means all listed markets the account may trade
  actions[]            // place | cancel | amend | cancel_all
  max_notional         // cap per order and/or open session exposure
  max_leverage
  expires_at
  nonce
  account_authorization
}
```

Rules:

1. The grant is invalid without the account authorization.
2. `expires_at` is required. An unbounded session is refused.
3. The session public key is stored. The session secret stays with the trader or the maker bot.
4. A new grant does not silently widen an old one. Widening is a new account-authorized grant.
5. The grant nonce prevents replay of an old grant after revocation.

Default lifetime is short enough that a stolen session dies without a withdrawal. Makers may use a longer grant only with tighter market and notional caps, plus a dead-man cancel. See [12](./12-market-makers.md).

## What each signer may do

| Action | Session key | Funds account |
| --- | --- | --- |
| Place, cancel, amend, cancel-all | Yes, inside the grant | Yes |
| Reduce-only close | Yes | Yes |
| Deposit | No | Yes |
| Withdraw | No | Yes |
| Forced exit | No | Yes |
| Change withdrawal address | No | Yes |
| Grant or revoke a session | No | Yes |
| Raise session limits | No | Yes |
| Read book and own positions | Yes | Yes |

A session cannot:

- withdraw
- change the exit address
- grant another session
- deposit on behalf of a different account
- sign an L1 transfer

If a session order would exceed the grant’s notional, leverage, market, or expiry, the matcher rejects it before it rests or fills.

## Order authorization

Every accepted order carries:

```text
OrderAuth {
  account_id
  session_id or account authorization
  order fields
  client_order_id
  signature
}
```

The matcher checks:

1. The session exists, is unexpired, and is not revoked.
2. The signature matches the session key, or the account if the account signed the order directly.
3. The action is inside the grant.
4. `client_order_id` is unique for that account. A replay returns the original result and does not place a second order.
5. Risk still applies. A valid signature does not override margin, mark validity, or market halt.

Cancel is allowed while a market is halted. A session may cancel its account’s orders. It may not cancel another account’s orders.

## Revocation and expiry

A session stops working when any of these happens:

- `expires_at` passes
- the account revokes it
- the account revokes all sessions
- the grant’s limits are replaced by a newer grant with the same session id, if that replacement path is used
- the account is in recovery, once recovery is active on the native path

Revocation is account-authorized. After revocation, new orders from that session are rejected. Resting orders placed by that session are cancelled and their unused margin locks return, unless the account asks to keep them and re-authorize them. Default: cancel them. A revoked bot should not keep quoting.

Expiry is checked at accept time and again at match time. An order that rested under a live session may still fill after expiry only if market policy says resting orders survive session expiry. Default: on expiry, cancel that session’s rests. The position remains. Expiry does not liquidate.

## Withdrawal address

The exit address is part of account state.

- It is set by the account, not by the session.
- A withdrawal pays only that address, unless the account authorizes a one-time destination in the withdrawal itself.
- Changing the address can wait for a delay on the native path, aligned with L1 deliberation, so a stolen session or a rushed change cannot redirect funds immediately.
- Forced exit pays the recorded exit address.

## Current rails and the native path

| Concern | Current rails | Native PQ path |
| --- | --- | --- |
| Login | Privy, EVM, Solana, Starknet | Same app login, bound to an L1 account |
| Funds account | Starknet wallet | Starknet L1 account |
| Custody signatures | Current Starknet authorization | Hash-based L1 authorization |
| Session grant | Signed by the funds wallet | Authorized by the L1 account |
| Order signatures | Session key | Session key |
| Withdrawal | Funds wallet | L1 account |
| Scheme change | Not the long-term story | Follow L1 agility. Account config can move to another supported scheme |

The trading account id stays stable across that migration. Session grants are reissued under the L1 account. Old current-rail grants do not become L1 custody authority.

L1 accounts have a config: owner keys, optional guardian, thresholds, and delays. CircuitX does not invent a second guardian system for trading. If the L1 account has a guardian, recovery of that account follows L1 recovery. After recovery, CircuitX sessions granted by the previous owner are revoked, and the recovered account issues new grants.

While an L1 config change is pending, fund-moving CircuitX actions that depend on the old config wait or are refused, matching the L1 rule that a pending change is not yet the config in force. Trading sessions already granted may continue only if the account’s published policy says so. Default: pending recovery or guardian change revokes trading sessions.

## One live custody action

L1 keeps fund-critical account actions orderly, including delayed transfers and one live path where the protocol requires it. CircuitX withdrawals and deposits on the native path follow that:

- one in-flight custody action per account at a time, if L1 requires it
- a withdrawal that is waiting on L1 delay is not a second free balance
- a session cannot start a custody action to bypass that queue

Trading continues under the session while a withdrawal of free equity is in flight, as long as the remaining settled equity still covers positions and rests.

## Maker and API keys

A market-maker bot uses a session grant, not the custody key.

Extra limits on that grant:

- markets the bot may quote
- max resting notional
- cancel-all allowed
- dead-man switch: missed heartbeat revokes the session or cancels its rests
- no withdrawal scope, ever

API keys used by the gateway are not a separate authority. They identify the session. The matcher still verifies the session signature on the order.

## What the settlement proof checks

For each order, cancel, and amend in a batch, the proof shows:

- the signer was the account or an active session of that account
- the session grant was authorized by the account
- the grant was unexpired and unrevoked at accept time
- the action was inside the grant

For each withdrawal and forced exit, the proof shows account authorization, not a session signature. See [10](./10-settlement-pq.md), [15](./15-batch-proof.md), and [16](./16-forced-exit.md).

## Secrets

- Session secrets, L1 seeds, and guardian keys are never logged, printed, or `Debug`-formatted.
- The gateway stores session public keys and grant records, not session secrets.
- A compromised session is revoked by the account. A compromised login is not enough to withdraw if withdrawal still needs the funds account.
- Constant-time checks apply to any secret-dependent verification CircuitX implements itself. L1 signature verification uses the L1 scheme rules.

## Failure behavior

| Event | Result |
| --- | --- |
| Bad session signature | Reject the order |
| Expired or revoked session | Reject new orders. Cancel that session’s rests by default |
| Session tries to withdraw | Reject |
| Account authorization missing on withdrawal | Do not debit settled equity |
| Replay of `client_order_id` | Return the original order result |
| Login session expired | Require login again. Open orders follow the trading-session rules, not the browser cookie |
| L1 account in recovery | Revoke trading sessions. Custody follows L1 recovery |

## Invariants

1. A session key cannot move funds out of the vault.
2. Every session grant is authorized by the funds account.
3. Every order is signed by the account or by an active session of that account.
4. Withdrawal and forced exit require account authorization.
5. The exit address changes only by account authorization.
6. Revocation stops new orders from that session.
7. Login identity is not custody authority on the native path.
8. Hash-based L1 signatures authorize custody and grants. They are not required on every order.
9. Secrets are not logged.
10. Matching mode does not change who owns the account.
