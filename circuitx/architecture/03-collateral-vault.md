# 03 — Collateral, vault, and cashflows

## Role

The vault is the single ledger where deposited collateral becomes **trading equity**, backs margin, pays and receives fees, funding, and realized PnL, and exits back to the user’s account.

Matching, risk, funding, liquidations, and settlement all post into this same ledger. No component may credit or debit user equity outside a vault posting.

---

## Settled vs unsettled buckets

Because matching runs off-chain and settles in proven STARK batches ([10](./10-settlement-pq.md)), the vault separates **settled** state from **live (unsettled)** state.

```text
Accepted STARK root (settled)
  ├── settled_cash         // deposits - withdrawals + settled realized PnL + settled fees/funding
  ├── settled_positions    // positions committed in the last accepted root
  └── settled_free_equity  // what can be withdrawn

Live matcher overlay (unsettled)
  ├── pending_deposits     // inbound transfers not yet final or not yet in an accepted batch
  ├── pending_fills        // matched on the book, not yet in an accepted batch
  ├── pending_locks        // margin locked by live resting orders
  └── pending_withdrawals  // requested, frozen from free equity, awaiting batch + L1 release
```

Rules:

1. **Withdrawals read `settled_free_equity` only.** Unproven fills and pending deposits are never withdrawable.
2. **Trading reads live equity**, bounded by settled cash plus finalized deposits, minus pending withdrawals and locks.
3. **A matcher crash** can discard unsettled overlay state. It cannot change `settled_cash` or `settled_positions`.
4. **Conservation** holds independently on the settled ledger after every accepted batch.

---

## Equity breakdown

Per account, valued in the collateral unit of account (USDC by default) using the validated collateral price and haircut from [04](./04-oracle-marks.md) and [05](./05-risk-margin.md):

```text
collateral_value = sum(asset_balance * collateral_price * (1 - haircut))
realized_cash    = deposits - withdrawals + realized_pnl - fees_paid + funding_net
unrealized_pnl   = sum(position_unrealized_pnl(confirmed_mark))

equity           = collateral_value + realized_cash + unrealized_pnl
locked_margin    = position_initial_margin + resting_order_locks + pending_withdrawals
free_equity      = max(0, equity - locked_margin)
```

| Bucket | Meaning | Withdrawable? |
| --- | --- | --- |
| **Free equity** | Unencumbered equity above position IM, resting locks, and pending withdrawals | Only the **settled** portion, on a valid mark |
| **Locked margin** | Backing open positions and resting CLOB orders | No |
| **Realized cash** | Settled deposits, withdrawals, closed PnL, fees, funding | Yes, once settled and not locked |
| **Unrealized PnL** | Mark-to-market delta on open positions | No, until realized and settled |
| **Pending withdrawal** | Frozen free equity waiting for batch debit and L1 release | In flight; cannot back new risk |

---

## System buckets (non-user accounts)

The vault tracks protocol accounts with the same accounting rules as user accounts:

| Bucket | Credits from | Debits to |
| --- | --- | --- |
| **Fee pool** | Taker fees, maker fees (when positive), protocol fee share | Maker rebates, protocol treasury |
| **Insurance fund** | Liquidation fees, liquidation penalties, configured fee share | Bad debt from underwater closes, backstop shortfalls |
| **Backstop account** | Protocol / designated MM capital | Absorbing thin-book liquidation remainders |

**Law:** maker rebates come from the fee pool, and bad debt comes from the insurance fund. Neither may mint unbacked equity.

---

## Cashflow postings

Every state change that touches money is an explicit posting in a batch:

### 1. Deposit

```text
1. User authorizes inbound transfer from funds account (current wallet or L1 PQ account).
2. Transfer reaches chain finality.
3. Batch includes Deposit { deposit_id, account_id, asset, amount }.
4. Proof verifies finality + idempotency; vault credits settled_cash.
5. Deposit becomes trading equity and, if unlocked, withdrawable.
```

- Pending or unconfirmed transfers are **not** credited and **not** withdrawable.
- `deposit_id` is idempotent. A retry cannot double-credit.

### 2. Order rest, fill, and cancel

```text
Rest:   free_equity → resting_order_locks
Fill:   resting_order_locks → position_initial_margin
        taker_fee / maker_fee posted between user and fee pool
        if reducing/closing: realized_pnl posted to realized_cash, excess margin → free_equity
Cancel: unused resting_order_locks → free_equity
```

Makers lock worst-case initial margin on resting sides. Cancelling an unsupported quote frees its lock without realizing PnL.

### 3. Funding

At each funding interval ([09](./09-funding-liquidations.md)):

```text
FundingEvent → debit paying side, credit receiving side
sum(debits) == sum(credits)
```

Funding posts into `realized_cash` inside the batch covering the interval boundary. It never posts from an invalid mark.

### 4. Liquidation and bad debt

```text
1. Cancel resting orders → free locks.
2. Execute liquidation fills against the book (inside liq_band) or backstop.
3. Realize PnL into realized_cash.
4. Debit liquidation fee and penalty (capped at remaining positive equity) → insurance fund.
5. If realized_cash < 0 (bad debt):
     credit account back to 0, debit insurance fund by the shortfall.
```

No account is left with silent negative equity after a liquidation settles.

### 5. Withdrawal

```text
1. User requests withdraw(amount) ≤ settled_free_equity.
2. Vault freezes amount into pending_withdrawals (cannot open new risk).
3. Batch includes Withdrawal { withdrawal_id, account_id, amount } and proves the debit.
4. User’s funds account (L1 PQ account on native path) authorizes the release.
5. Chain confirms release → clear pending_withdrawals.
```

- Session keys cannot initiate or redirect a withdrawal ([02](./02-accounts-auth.md)).
- Withdrawals are blocked while the mark is invalid, except through the forced-exit path.

---

## Forced-exit valuation

If batches stop being accepted for longer than `escape_delay`, users exit from the **last accepted root**. The full claim, valuation, delay, and payment rules are in [16](./16-forced-exit.md).

```text
1. Start from the user’s settled cash, positions, and rests in the last accepted root.
2. Cancel settled rests and unlock. Cancel realizes no PnL.
3. Value open positions at the last committed valid mark for each market.
4. Compute exit_equity = max(0, settled equity after those closes).
5. User authorizes forced exit with the funds account (L1 PQ account).
6. Vault pays exit_equity to the recorded exit address after the claim delay.
```

Rules:

- Unsettled fills that never made it into an accepted batch are **not** included in forced-exit valuation.
- Open positions are closed/valued deterministically from the last committed valid mark — not from an operator quote.
- If a valid newer batch lands before payment and supersedes the claim under published rules, the newer root governs.

---

## Invariants

1. `equity == collateral_value + realized_cash + unrealized_pnl`, with `free_equity + locked_margin == equity` (when `equity >= 0`).
2. Across every accepted batch, `sum(user_equity_deltas) + fee_pool_delta + insurance_delta == deposits - withdrawals`. Nothing is created or destroyed.
3. Deposits credit once, and only after chain finality and batch acceptance.
4. Withdrawals debit `settled_free_equity` only and require funds-account authorization.
5. Unproven matches and unrealized PnL are never withdrawable.
6. Maker rebates are funded from the fee pool; bad debt is funded from the insurance fund.
7. Forced exit values open positions from the last accepted root and the last committed valid mark ([16](./16-forced-exit.md)).
8. Collateral haircuts and depeg halts ([05](./05-risk-margin.md)) apply before any equity counts as margin or withdrawable value.
