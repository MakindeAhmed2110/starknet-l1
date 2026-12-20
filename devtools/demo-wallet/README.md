# Demo wallet (dev and testing only)

A web wallet for testing Starknet L1 transactions on a devnet by hand: a tool for developers
and testers, not for users. It signs with devnet keys, keeps their seeds unencrypted in the
browser's storage, and must never touch anything of value.

- Status: make an account in the browser, mint tokens into it from the devnet's faucet, send
  transfers to up to 16 recipients and follow each transaction to its block. Send combines
  payments by address and sorts them before review. Remove the last recipient to advance
  the nonce without paying anyone. The usual fee and delay rules apply.
  Send takes optional metadata, `0x` and 64 hex digits, which is signed with the
  transaction and public in the chain.
- **Wallet and Explorer.** Switch tabs to keep a search open alongside your wallet session.
  Follow a transaction hash, block or account address into Explorer. The adjacent icon
  copies the value. Links in an open form use another tab so the draft stays in place.
  The live block in the header always opens the latest block.
- **Block explorer.** Choose **Block** to browse the last 20 blocks. Search by height
  (`42` or `#42`), a full `0x` block hash or `latest`. **Network stats** shows pace,
  throughput and fill. Open **Block details** for gas, timing and identifiers. Transactions
  appear five at a time, yours first. Expand a transaction for recipients, fees and metadata.
  Choose **Transaction** and paste a full transaction hash, or select **View status**
  in an expanded row. Inclusion and payment are separate. A delayed transfer may still
  be waiting, released or dropped. Activity and Explorer count down to the earliest
  release time. After that, a block must still confirm release or cancellation.
  Pending policies have a separate activation countdown.
  When there is no inclusion the node cannot distinguish
  a pooled transaction from one it has never seen.
  Choose **Account** and enter a funded number or full address to inspect the balance,
  nonce, rules, signing keys, watchtowers and alerts. **Pending policy** highlights
  changes and shows the expected activation time. Initial public keys can be unavailable.
  Results refresh when the head changes. Inspecting an account leaves the active account
  and watch list unchanged.

It signs and prices transactions with `ledger_core` itself, compiled to WebAssembly, so its
encoding, hashes, signatures and gas are the node's.

The wallet signs version 1 transactions. It warns that it needs an update if the node's
`spq_getNetwork.tx_versions` list omits 1. When several transfer rules are active, choose one in Send.
The wallet signs with as many of the account's keys as the rule asks (for an alert, as its watcher
threshold asks) and as many of the guardian's keys as the guardian's threshold, up to the ledger's
twelve owner and six guardian signatures, when this browser holds them. A required guardian can
sign here or in a second wallet.

## Accounts and Mint

- **Addresses.** Genesis funds the hash of each original public key. An account starts with
  one key, no guardian and no delay. A single-signature payment to an existing
  recipient costs 53,000 gas without metadata and 53,512 with it.
- **Accounts made in the browser.** The wallet draws the seed with `crypto.getRandomValues`
  and stores it in this browser, with the address the seed gives. When the network accepts
  several signature schemes, the key is of the one picked beside **Create an account**, or in
  the Node card for the accounts after. **Export accounts**
  writes these accounts, the watch list and the keys this browser made for recoveries, key
  rotations and added keys to a JSON file, seeds included; **Import accounts** adds a file's
  accounts to those the browser holds, and refuses the file if an account's seed gives another
  address or the seed of one of those keys does not load. What the browser holds wins over the file.
- **Guardians.** Every account can send immediately under its initial policy. In **Policy → Security**,
  enter a funded account number or a full address. Choose which actions require co-signing.
  Use **Rules** to configure individual triplets. Odd funded accounts also offer an optional
  Account 0 preset with the original ten or thirty minute delays. It replaces both lists of rules.
  The current policy determines who signs a change, even when replacing the guardian.
- **Co-signing.** One confirmation uses every key the action needs if this browser has them:
  as many of the account's keys as the rule's owner threshold, and as many of the guardian's keys
  as its guardian threshold. Funded devnet keys are public. Otherwise choose **Request approval**,
  keep the review open and share the JSON file.
  In the other wallet, select the guardian account and choose **Approve as guardian → Open request**.
  Verify the sender, action, fee and rule before choosing **Sign & return**, which signs with as
  many of the guardian's keys as its threshold asks. Import the signed reply
  in the original review and confirm; the wallet refuses a reply with another number of guardian
  signatures, or one from a key the guardian's policy in force does not name. These files contain
  transaction data, never seeds.
  A guardian-only approval can be submitted by anyone with the file. For external recovery,
  the wallet keeps the replacement keys before sharing the request for that reason.
- **Delayed transfers.** Inclusion
  charges the fee. Release attempts the payment from the then-current balance.
  The wallet reads `effect` beside the block entry's body to identify immediate
  payments without a separate status lookup for each incoming transfer.
  When bodies are missing, the chain panel marks the block as incomplete and keeps
  the hashes in their original slots. If the node rejects an oversized block batch
  (`-32011`), the wallet halves that batch until each read fits or one block
  still fails. It keeps the other blocks and never retries submissions this way.
  Activity lists the known transfers in the
  details without assigning the entire balance change to one sender.
  Activity shows a queued payment as Delayed, then Released, or Dropped when a policy change canceled it or the balance no longer covered
  it. A recipient's Activity shows the amount as received in the block that released it, and
  names its sender from the block that included it: the release block lists the transaction
  (`spq_getBlock` with `releases`). The transaction status gives both the original inclusion
  height and the final release height. Once included, that status determines when
  the amounts moved, even if the preview predicted a different delay. After detecting
  a chain reorganization the wallet rechecks affected inclusions and releases.
  It resumes tracking absent submissions because absence from the chain says
  nothing about eviction. It also recalculates Activity from the latest balance
  observed on both branches. This keeps a reversed payment from appearing as a
  deposit. If there is no shared balance, Activity marks the interval incomplete
  and starts tracking changes from the next successful balance read.
- **Policy.** Open **Current policy** to see the active rules. **Rules** edits up to six
  alternatives each for transfers and policy changes. Each specifies the required owner
  signatures, whether a guardian signs and the delay. Authorize the proposal with a rule
  already in force. In **Watchtowers**, choose suggestions or enter a funded account
  number or a full `0x` address. Follow up to six distinct addresses. **Security** controls
  alert signing, guardian recovery and the account's keys. Rotation replaces the account's keys by
  one made in this browser. **Add keys made in this browser** (**More new keys, beside the new
  key** while rotating), under **Alerts & signing keys**, adds more beside the keys in force or the
  rotated one, up to the twelve a policy holds. New keys are of a scheme the network accepts. With
  more than one key the rules and the watcher threshold offer values up to the number of keys, and
  the guardian threshold up to six of them. Once the change takes effect the wallet signs with the
  keys this browser holds and keeps the same address.
  **Review changes** compares the current policy with the proposal before signing. A key
  rotation shows each current and proposed public key and its scheme. Expand **Watchtowers**
  to check full addresses, or select **Full policy** to see the entire proposal.
  Resubmitting the active policy cancels earlier queued payments. A pending
  change blocks outgoing transfers until activation. A shorter base delay
  can replace it immediately and an equal one after five minutes.
- **Recovery.** Turning recovery on adds a change rule that the guardian signs
  alone. It starts with the first change rule’s delay and can be edited independently. **Recover** makes in this
  browser a new key for each of the account's keys, of any scheme the network accepts, and has
  the guardian sign a change alone that makes them the account's keys, so that its rules and
  thresholds still hold. The account pays the fee. The wallet keeps the new keys'
  seeds before sharing or submitting a recovery. For a locally signed recovery,
  it marks the keys refused if submission fails definitively. Once the account's policy in force
  names those keys, the wallet signs for the account with them. Each action then
  names the account as its sender, since a key's own address is another. Until
  then, or if an owner's change replaces the recovery, the current keys keep
  signing. With the checks off, Recover on an account without a recovery
  rule signs for its owner rule, and the node refuses it.
- **Alerts.** Enable the account's watcher threshold to issue alerts. A strict
  increase applies immediately. A decrease or clear requires the current
  duration to have elapsed from the last change. Alerts persist until changed.
  Send includes the largest active watcher delay when previewing a payment.
- **The faucet.** One account the genesis funds, the last even one by default (254 of 256 locally, 510 of 512 on dev-01), whose
  key every wallet derives, as anyone can derive a devnet's funded keys. Mint is a transfer from
  the faucet to your account; the faucet pays the fee. It sends one transaction per block, since the pool holds one per
  account: when it is busy, Mint waits for the next block and tries again, up to 5 times.
- **The last twelve funded accounts** (244 to 255 on a default local devnet) are left to people: the faucet and,
  for people who want a funded key, the other eleven. The wallet reads how many accounts the
  devnet funds from the node. The devnet's transaction simulator stays off them when it runs
  with `--tx-simulator-accounts` set to the funded count less twelve (`TX_SIMULATOR_ACCOUNTS=244`
  for 256 accounts); otherwise it races anyone using those accounts for their nonces, the faucet included.

## Checks off

The header's **Checks** switch turns the wallet's own checks off, to send transactions the node
must refuse and see how it answers. A chain block never holds a transaction that fails: the node
refuses it when it is submitted, so the refusal is what there is to see.

- **What changes.** Send no longer stops a transfer the balance does not cover, one to the
  account itself, or one using a nonce this wallet already submitted. The review warns you before sending.
  A **Break it** list puts one fault in the transfer on purpose: an amount above the balance or of
  0, a spent nonce or one ahead, a price below the network minimum, a replacement that does not
  outbid the pool transaction, a transfer of an account with a guardian signed by the owner
  alone, a broken signature or malformed bytes (`lib/faults.ts`).
  Policy and Alert offer their own policy, level, nonce and fee faults.
- **Testing policy limits.** In **Rules**, set the owner count independently of the guardian
  requirement, try a transfer delay over a week, repeat a rule or remove the last one. Zero
  owners and a required guardian means the guardian signs alone. Zero owners without a guardian
  leaves no signer. In **Security**, **Off** disables the watcher or guardian role while **0**
  tests an explicit zero threshold. The owner and role selectors go up to 13, one above the
  logical key limit.
- **Where the test runs.** Review checks the proposed fields with the same ledger constructors
  the node uses. When they reject a policy, the wallet shows the diff and the reason locally.
  Nothing is signed or sent. Choose **Edit policy** to keep working on the draft. Policies
  that can be encoded go through the usual review and submission path, including tests of
  rules the node checks against live account state.
- **What it expects.** The RPC checks the body and signatures before admission.
  The node checks the nonce, selected row, required roles, pending changes,
  balance and any competing submission. Account reads
  show chain state only. A locally pending transaction might have left the pool, so a retry can
  succeed or return `REPLACEMENT_UNDERPRICED` with the competing hash. After sending, the sheet shows
  the node's answer against the prediction, and Activity keeps the fault
  with the transaction. An answer the rules do not give is worth a look: the bug is in the node or
  in the wallet.
- **What stays.** Mint is always checked: the faucet is shared, and a broken nonce there would
  stop everyone's mints. The checks come back on when the page reloads.

## The node API

The browser calls the node's JSON-RPC API directly, at `NEXT_PUBLIC_SPQ_RPC_URL` (`POST /v0`,
params by name): the methods listed in
[`docs/DEVNET.md`](../../docs/DEVNET.md#the-json-rpc-api). `lib/nodeApi.ts` is the one file that knows
the wire format: its request and answer shapes and its error codes. The app is a static site: no
server route, no token. A deployment's endpoint may answer only some networks; the wallet says so
when it gets a 403.

## Layout

| Path | What |
| --- | --- |
| `signer/` | Rust compiled to WebAssembly with wasm-bindgen. The signer uses [the shared devnet key derivation](../../crates/fakes/src/funded_account.rs) and `ledger_core` to build, price, sign and decode transactions. It also derives accounts from browser-generated seeds. The mnemonic reference implementation in `mnemonic_account.rs` follows [the derivation guide](../../docs/WALLET_KEY_DERIVATION.md). The wallet pages do not use it yet. |
| `lib/` | The TypeScript side: the node API client (`nodeApi.ts`), the chain panel's figures (`chain.ts`), the faults and the answers they should get (`faults.ts`), accounts and the faucet, the file of exported accounts (`cast.ts`), the signer worker (`signer/`), amounts, balance tracking and the log of sent transactions. |
| `components/`, `app/` | The Next.js app: the wallet screen (`WalletApp`), its activity rows (`ActivityList`), the status line and chain panel (`ChainPanel`), the copy chips (`Copy`), and the Send and Mint flows. |
| `scripts/` | `build-signer.sh` builds `signer/` into `signer-pkg/` and `public/signer/`; `vercel-build.sh` is Vercel's build; `verify-devnet.mjs` sends payments, policy changes, an alert, a recovery, a key rotation and a payment of eighteen signatures signed by the built signer to a running devnet. |

## Run it locally

Needs the repository's Rust toolchain with the WebAssembly target, wasm-pack, Node 22 or later
and pnpm 9:

```bash
rustup target add wasm32-unknown-unknown
```

```bash
pnpm install
```

```bash
NEXT_PUBLIC_SPQ_RPC_URL=http://127.0.0.1:9545/v0 pnpm dev
```

`pnpm dev` builds the signer, then serves the wallet on http://localhost:3000. It needs a node
that serves the API at that URL, such as a devnet from the repository root, whose 256 funded
accounts leave 244 to 255 to people:

```bash
API_PORT=9545 TX_SIMULATOR_ACCOUNTS=244 scripts/devnet.sh 1
```

| Variable | What | Default |
| --- | --- | --- |
| `NEXT_PUBLIC_SPQ_RPC_URL` | The node API's URL, which the browser calls | `http://127.0.0.1:9545/v0` |
| `NEXT_PUBLIC_FAUCET_INDEX` | The funded account Mint pays from, an even one of the last twelve; another is ignored | the last even funded account |
| `NEXT_PUBLIC_NETWORK_LABEL` | The devnet's name in the top bar | `devnet` |
| `NEXT_PUBLIC_FUNDED_ACCOUNTS` | How many accounts the devnet funds, when the node does not say | `512`, as on dev-01 |
| `NEXT_PUBLIC_SCHEME` | The scheme a new account's key is of until another is picked, when the network accepts it; otherwise its first. A rotation or recovery starts from the account's own scheme | `SLH-BLAKE2s-128s` |

## Test it

```bash
cd signer && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked
```

```bash
pnpm run build:signer && pnpm run typecheck && pnpm test && pnpm exec next build --webpack
```

The TypeScript tests load the built signer in Node, so they need `pnpm run build:signer` first.
The build uses webpack: Turbopack's production build copies the signer worker's TypeScript as a
raw file instead of bundling it, and the page then has no signer. The [CI workflow](../../.github/workflows/demo-wallet.yml)
runs these checks when the demo wallet, `crates/ledger_core`, `crates/fakes`,
`crates/starknet-pq-devnet/src/funded_addresses.in`, `docs/wallet_key_derivation_vectors.json`
or the workflow itself changes.

None of those checks runs a node. To check the built signer against one, start a devnet as above
and run:

```bash
node scripts/verify-devnet.mjs
```

It pays an account made on the spot from the last funded account, sends that account's first
payment and its second, then a payment of the odd funded account beside the faucet, co-signed by
account 0, and checks that each is included at the gas the signer previewed and that the
co-signed one queues the largest possible amount while paying just the fee.
Resubmitting the active policy cancels it.
The new account follows a fresh account that opts into watcher authority.
The script raises a two-hour alert and checks that the follower's payment
is scheduled for exactly two hours after inclusion. Last, an account of twelve keys whose transfer
rule asks all twelve and a guardian of six keys that approves with all six pay, and the script
checks the payment's gas against the preview for those counts.
Pass the node API URL as the script argument for a different endpoint.

## Deploy on Vercel

A Vercel project with Root Directory `devtools/demo-wallet` and the variables above. The site is
static (`output: "export"`). `vercel.json` sets pnpm and `scripts/vercel-build.sh`, which installs
Rust and wasm-pack before the build, since Vercel's image has neither.
