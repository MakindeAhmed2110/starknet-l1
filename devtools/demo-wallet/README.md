# Demo wallet (dev and testing only)

A web wallet for testing Starknet L1 transactions on a devnet by hand: a tool for developers
and testers, not for users. It signs with devnet keys, keeps their seeds unencrypted in the
browser's storage, and must never touch anything of value.

- Status: make an account in the browser, mint tokens into it from the devnet's faucet, send
  immediate transfers (up to 16 recipients in one transaction, typed or pasted as a list), follow each to its block, and watch accounts' balances change block by
  block. Send takes optional metadata, `0x` and 64 hex digits, which is signed with the
  transaction and public in the chain. The status line in the header opens a chain panel: the last
  20 blocks, their pace, throughput and fill, and any block's figures and transactions, with their
  metadata, all from `spq_getBlock`.

It signs and prices transactions with `ledger_core` itself, compiled to WebAssembly, so its
encoding, hashes, signatures and gas are the node's.

The wallet signs version 1 transactions. It warns that it needs an update if the node's
`spq_getNetwork.tx_versions` list omits 1. The owner signs each payment, together with the
guardian if the account has one.

## Accounts and Mint

- **Addresses.** Genesis funds the hash of each original public key. An account starts with
  one key, no guardian and no delay. A payment to an existing recipient costs 53,128 gas
  without metadata and 53,640 with it, whether it is the first payment or a later one.
- **Accounts made in the browser.** The wallet draws the seed with `crypto.getRandomValues`
  and stores it in this browser. On load it re-derives addresses from saved seeds. Start a
  fresh devnet after the address change. Balances at old addresses do not migrate.
- **Even and odd funded accounts.** A funded account of even index is its key alone, with no
  delay. For a fresh odd account, choose **Set up guardian** to sign an owner-only config
  change at nonce zero. Once it lands, account 0 co-signs transfers and
  they wait: the network's shortest transfer delay (3 minutes), or ten block intervals within the
  transfer delays for one of index 3 modulo
  4, which is why the signer's derivation takes the block interval and the transfer delays the
  node reports (`spq_getNetwork`'s `delay_params`; a node that reports none was built when they
  were 2 seconds to 7 days). For an odd one the wallet derives account 0's key too and signs
  with both: Send says so and its button reads "Sign with both keys". Account 0 can co-sign before sending its own
  first transaction. The block that includes the transfer takes its fee; a later block, the
  first stamped at or after its release time, pays the amounts. Activity shows it as Delayed,
  then Released, or Dropped when a config change canceled it or the balance no longer covered
  it. A recipient's Activity shows the amount as received in the block that released it, and
  names its sender from the block that included it: the release block lists the transaction
  (`spq_getBlock` with `releases`). The transaction status gives both the original inclusion
  height and the final release height. The wallet keeps checking absent submissions because
  absence from the chain says nothing about eviction.
- **Config.** The account's Config sheet shows its config in force (its delays, recovery,
  guardian and watchtowers) and the change it requested last. It sends a change of the
  transfer delay, the owner delay or the watchtowers it follows, from the network's list, or the
  change that sets nothing, which cancels the account's waiting transfers and does nothing else.
  Every change cancels them, and waits its signers' delay: the transfer delay when the owner and
  the guardian sign, the owner delay when the owner signs alone. Until it is due the node refuses
  the account's transfers, and the account shows when that is. A later change replaces one that
  waits: at once if stronger signers sign it, and if the same ones do, once the network's
  shortest transfer delay has passed since the first.
- **Alerts.** A funded account that is one of the network's watchtowers has an Alert button. It
  raises the watchtower's alert to a level of the network's table, signed by the watchtower alone.
  An alert only rises: a level at or below the active one is refused, and it ends when it expires,
  its level's step after it was first raised. While it is
  active, a transfer of an account that follows the watchtower waits at least that step from its
  request, whatever the account's transfer delay, and a change of that account not yet due when
  the alert is raised, and due before the alert expires, waits until it does. The watchtower shows
  its alert, a follower the active alerts of the watchtowers it follows, and Send prices a
  follower's transfer as one that waits.
- **The faucet.** One account the genesis funds, the last even one by default (510 of 512), whose
  key every wallet derives, as anyone can derive a devnet's funded keys. Mint is a transfer from
  the faucet to your account; the faucet pays the fee. It sends one transaction per block, since the pool holds one per
  account: when it is busy, Mint waits for the next block and tries again, up to 5 times.
- **The last twelve funded accounts** (500 to 511 of 512) are left to people: the faucet and,
  for people who want a funded key, the other eleven. The wallet reads how many accounts the
  devnet funds from the node. The devnet's transaction simulator stays off them when it runs
  with `--tx-simulator-accounts` set to the funded count less twelve (`TX_SIMULATOR_ACCOUNTS=500`
  of 512); otherwise it races anyone using those accounts for their nonces, the faucet included.

## Checks off

The header's **Checks** switch turns the wallet's own checks off, to send transactions the node
must refuse and see how it answers. A chain block never holds a transaction that fails: the node
refuses it when it is submitted, so the refusal is what there is to see.

- **What changes.** Send no longer stops a transfer the balance does not cover, one to the
  account itself, or one using a nonce this wallet already submitted. The review warns you before sending.
  A **Break it** list puts one fault in the transfer on purpose: an amount above the balance or of
  0, a spent nonce or one ahead, a price below the base price, a replacement that does not
  outbid the pool transaction, a transfer of an account with a guardian signed by the owner
  alone, a broken signature, or bytes one short or one too many (`lib/faults.ts`). Config has a
  list of its own (`lib/configChange.ts`): a spent nonce or one ahead, a delay above the
  network's longest, a config that names its own account or a watchtower the network does not
  list, a change weaker than the one that waits or inside the spacing after it, a priority above
  the network's cap for a change, a broken signature, or bytes one short.
  So does Alert (`lib/alerts.ts`): a spent nonce or one ahead, a level that names no step, one not
  above the active alert, a priority above the network's cap for an alert, a broken signature, or
  bytes one short.
- **What it expects.** The review gives the answer the node's rules give the transfer, in the
  order `spq_submitTransaction` checks: the bytes, the signature, whether the node already holds
  this very transaction (the same body), the Amount rule, the nonce, the signer set, a pending
  config change that blocks transfers, the balance and the replacement margin. Account reads
  show chain state only. A locally pending transaction might have left the pool, so a retry can
  succeed or return `MARGIN_NOT_MET` with the competing hash. After sending, the sheet shows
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
| `signer/` | A Rust crate in a Cargo workspace of its own: `ledger_core` compiled to WebAssembly with wasm-bindgen. It derives the devnet's funded accounts (`funded_account.rs`, a copy of the devnet's derivations, checked against addresses the devnet's tests pin too) and accounts from browser-drawn seeds, holds the reference implementation of the wallets' key derivation from a mnemonic (`mnemonic_account.rs`, `docs/WALLET_KEY_DERIVATION.md`; the wallet's pages do not use it yet), builds, prices and signs payments, and decodes transactions of every kind. |
| `lib/` | The TypeScript side: the node API client (`nodeApi.ts`), the chain panel's figures (`chain.ts`), the faults and the answers they should get (`faults.ts`), accounts and the faucet, the signer worker (`signer/`), amounts, balance tracking and the log of sent transactions. |
| `components/`, `app/` | The Next.js app: the wallet screen (`WalletApp`), its activity rows (`ActivityList`), the status line and chain panel (`ChainPanel`), the copy chips (`Copy`), and the Send and Mint flows. |
| `scripts/` | `build-signer.sh` builds `signer/` into `signer-pkg/` and `public/signer/`; `vercel-build.sh` is Vercel's build; `verify-devnet.mjs` sends payments signed by the built signer to a running devnet. |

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
| `NEXT_PUBLIC_SCHEME` | Preferred scheme for new keys when enabled, otherwise the first supported tag | `SLH-BLAKE2s-128s` |

## Test it

```bash
cd signer && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked
```

```bash
pnpm run build:signer && pnpm run typecheck && pnpm test && pnpm exec next build --webpack
```

The TypeScript tests load the built signer in Node, so they need `pnpm run build:signer` first.
The build uses webpack: Turbopack's production build copies the signer worker's TypeScript as a
raw file instead of bundling it, and the page then has no signer. CI runs all of this
(`.github/workflows/demo-wallet.yml`) when anything here changes.

None of those checks runs a node. To check the built signer against one, start a devnet as above
and run:

```bash
node scripts/verify-devnet.mjs
```

It pays an account made on the spot from the last funded account, sends that account's first
payment and its second, then a payment of the odd funded account beside the faucet, co-signed by
account 0, and checks that each is included at the gas the signer previewed and that the
co-signed one waits for its release. Then that account cancels the transfer with a change that
sets nothing. Its outcome stays null until a release block records the cancellation.
The new account sets an owner delay and follows a watchtower, in force from its block on. That watchtower then raises
an alert, which its record must hold for the level's step from the initial raise. The account
made on the spot then pays. Though it has no transfer
delay, the transfer must wait at least the alert's step. When a rerun finds the watchtower's
alert ending within four block intervals, too soon to check that wait, it sends no payment and
exits with 2, not a pass: run it again once the alert has ended. It takes the node API's URL as its argument when that is not the default.

## Deploy on Vercel

A Vercel project with Root Directory `devtools/demo-wallet` and the variables above. The site is
static (`output: "export"`). `vercel.json` sets pnpm and `scripts/vercel-build.sh`, which installs
Rust and wasm-pack before the build, since Vercel's image has neither.
