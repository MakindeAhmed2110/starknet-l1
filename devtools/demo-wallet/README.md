# Demo wallet (dev and testing only)

A web wallet for testing Starknet L1 transactions on a devnet by hand: a tool for developers
and testers, not for users. It signs with devnet keys, keeps their seeds unencrypted in the
browser's storage, and must never touch anything of value.

- Status: make an account in the browser, mint tokens into it from the devnet's faucet, send
  immediate transfers (up to 16 recipients in one transaction, typed or pasted as a list), follow each to its block, and watch accounts' balances change block by
  block. The status line in the header opens a chain panel: the last 20 blocks, their pace,
  throughput and fill, and any block's figures and transactions, all from `spq_getBlock`.

It signs and prices transactions with `ledger_core` itself, compiled to WebAssembly, so its
encoding, hashes, signatures and gas are the node's.

It signs the account design's transaction format, which the node API names `action`
(`tx_format` of `spq_getNetwork`): a payment is an action of transfers, signed by the owner, or
on an account with a guardian by the owner and the guardian together. Against a node that names
another format it says it needs an update, and sends nothing the node would take.

## Accounts and Mint

- **An account is a key and a declaration.** An address is the hash of a declaration: a
  definition (one key, with its delays, watchtowers and guardian) and a salt. An account made in
  the browser is one key that signs alone, with no delay and no guardian.
  The account's first transaction carries the declaration, and the node writes the definition to
  the state then: that transaction is 91 bytes longer and costs 5,232 more gas than later ones
  (58,408 against 53,176 for one transfer to an account that has a record).
- **Accounts made in the browser.** A random seed of the scheme's length, drawn with
  `crypto.getRandomValues` and kept in the browser's storage. The salt is 32 zero bytes: the
  wallet keeps one account per key, so the seed alone gives the address back. The first
  transfer into the address creates its record, and the account's own first transaction
  declares it. An account stored by a wallet of the earlier transaction format, under its key's
  own address, gets its declared address when the wallet loads it; it holds nothing there until
  it is paid again.
- **Funded accounts.** The devnet funds each at the address of its declaration: the key it
  derives from the network id and the index, and that index's definition, under a salt it
  derives from the same two. The signer keeps a copy of these derivations.
- **Even and odd funded accounts.** A funded account of even index is its key alone, with no
  delay. One of odd index names account 0 as its guardian, which co-signs its transfers, and
  they wait: the network's shortest transfer delay (3 minutes), or ten block intervals within the
  transfer delays for one of index 3 modulo
  4, which is why the signer's derivation takes the block interval and the transfer delays the
  node reports (`spq_getNetwork`'s `delay_params`; a node that reports none was built when they
  were 2 seconds to 7 days). For an odd one the wallet derives account 0's key too and signs
  with both: Send says so and its button reads "Sign with both keys". Account 0 must have
  declared its config, which names its key, with a transaction of its own; the devnet's load
  wallet sends from it. The block that includes the transfer takes its fee; a later block, the
  first stamped at or after its release time, pays the amounts. Activity shows it as Delayed,
  then Released, or Dropped when a config change canceled it or the balance no longer covered
  it. A recipient's Activity shows the amount as received in the block that released it, and
  names its sender from the block that included it: the release block lists the transaction
  (`spq_getBlock` with `releases`), and its status gives that block's height.
- **The faucet.** One account the genesis funds, the last even one by default (510 of 512), whose
  key every wallet derives, as anyone can derive a devnet's funded keys. Mint is a transfer from
  the faucet to your account; the faucet pays the fee. It sends one transaction per block, since the pool holds one per
  account: when it is busy, Mint waits for the next block and tries again, up to 5 times.
- **The last twelve funded accounts** (500 to 511 of 512) are left to people: the faucet and,
  for people who want a funded key, the other eleven. The wallet reads how many accounts the
  devnet funds from the node. The devnet's load wallet stays off them when it runs with
  `--wallet-accounts` set to the funded count less twelve (`WALLET_ACCOUNTS=500` of 512);
  otherwise it races anyone using those accounts for their nonces, the faucet included.

## Checks off

The header's **Checks** switch turns the wallet's own checks off, to send transactions the node
must refuse and see how it answers. A chain block never holds a transaction that fails: the node
refuses it when it is submitted, so the refusal is what there is to see.

- **What changes.** Send no longer stops a transfer the balance does not cover, one to the
  account itself, or one while the account has a transaction in the pool; it says so and sends it.
  A **Break it** list puts one fault in the transfer on purpose: an amount above the balance or of
  0, a spent nonce or one ahead, a price below the base price, a replacement that does not
  outbid the pool transaction, a transfer of an account with a guardian signed by the owner
  alone, a broken signature, or bytes one short or one too many (`lib/faults.ts`).
- **What it expects.** The review gives the answer the node's rules give the transfer, in the
  order `spq_submitTransaction` checks: the bytes, the signature, whether the node already holds
  this very transaction (the same body), the Amount rule, the nonce, the signer set, a pending
  config change that blocks transfers, the balance, the replacement margin. After sending, the sheet shows the node's answer against it, and Activity keeps the fault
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
| `signer/` | A Rust crate in a Cargo workspace of its own: `ledger_core` compiled to WebAssembly with wasm-bindgen. It derives the devnet's funded accounts (`funded_account.rs`, a copy of the devnet's derivations, checked against addresses the devnet's tests pin too) and accounts from browser-drawn seeds, builds, prices and signs payments, and decodes transactions of every kind. |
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
API_PORT=9545 WALLET_ACCOUNTS=244 scripts/devnet.sh 1
```

| Variable | What | Default |
| --- | --- | --- |
| `NEXT_PUBLIC_SPQ_RPC_URL` | The node API's URL, which the browser calls | `http://127.0.0.1:9545/v0` |
| `NEXT_PUBLIC_FAUCET_INDEX` | The funded account Mint pays from, an even one of the last twelve; another is ignored | the last even funded account |
| `NEXT_PUBLIC_NETWORK_LABEL` | The devnet's name in the top bar | `devnet` |
| `NEXT_PUBLIC_FUNDED_ACCOUNTS` | How many accounts the devnet funds, when the node does not say | `512`, as on dev-01 |
| `NEXT_PUBLIC_SCHEME` | The scheme to sign with, when the node does not say | `SLH-BLAKE2s-128s` |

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
co-signed one waits for its release. It takes the node API's URL as its argument when that is
not the default.

## Deploy on Vercel

A Vercel project with Root Directory `devtools/demo-wallet` and the variables above. The site is
static (`output: "export"`). `vercel.json` sets pnpm and `scripts/vercel-build.sh`, which installs
Rust and wasm-pack before the build, since Vercel's image has neither.
