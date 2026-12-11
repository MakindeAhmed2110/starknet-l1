#!/usr/bin/env node
// Checks the built signer (signer-pkg/, from `pnpm run build:signer`) against a running devnet:
// it signs three payments as the wallet does, submits each to the node API and follows it into a
// block, and checks that the node charged exactly the gas the signer previewed.
//
//   1. a mint: the devnet's last funded account of even index, which signs alone, pays an account
//      made here, which has no record;
//   2. that account's first payment, which declares it;
//   3. its second payment, which carries no declaration.
//
//   node scripts/verify-devnet.mjs [node API URL, default http://127.0.0.1:9545/v0]
//
// The devnet's own wallet must leave that account alone (WALLET_ACCOUNTS below the
// funded count), or it races this script for that account's nonce.
import { webcrypto } from "node:crypto";
import { readFileSync } from "node:fs";

import init, { WalletKey, seedLength } from "../signer-pkg/demo_wallet_signer.js";

const url = process.argv[2] ?? "http://127.0.0.1:9545/v0";
const WAIT_MS = 180_000;
let nextId = 1;

/** One JSON-RPC call; a refusal throws with its name and data. */
async function call(method, params) {
  const response = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: nextId++, method, ...(params === undefined ? {} : { params }) }),
  });
  const answer = await response.json();
  if (answer.error !== undefined) {
    throw new Error(`${method}: ${answer.error.message} ${JSON.stringify(answer.error.data ?? "")}`);
  }
  return answer.result;
}

function check(condition, message) {
  if (!condition) throw new Error(`FAILED: ${message}`);
}

/** Polls the status of `hash` until a block includes it. */
async function included(hash) {
  const deadline = Date.now() + WAIT_MS;
  for (;;) {
    const status = await call("spq_getTransactionStatus", { hash });
    if (status.status === "included") return status;
    check(Date.now() < deadline, `${hash} is ${status.status} after ${WAIT_MS / 1_000} s`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/**
 * Pays `amount` from the account of `key` to `recipient`, and checks the block took what the
 * signer previewed: the amount and the fee of the previewed gas. Returns the preview.
 */
async function pay(what, network, key, recipient, amount) {
  const [tip, sender, receiver] = await Promise.all([
    call("spq_getTip"),
    call("spq_getAccount", { address: key.address }),
    call("spq_getAccount", { address: recipient }),
  ]);
  const request = {
    network: network.network_id,
    nonce: sender.nonce,
    price: (BigInt(tip.next_base_price) * 2n).toString(),
    priority: "1",
    transfers: [{ recipient, amount: amount.toString() }],
  };
  // The owner signs a payment from the key's own account.
  const { transfers, ...prices } = request;
  const payment = { ...prices, signerSet: "owner", action: { kind: "transfers", transfers } };
  const newRecipients = receiver.exists ? [] : [recipient];
  const preview = JSON.parse(
    key.previewAction(
      JSON.stringify(payment),
      JSON.stringify({ newRecipients, basePrice: tip.next_base_price, balance: sender.balance }),
    ),
  );
  check(preview.balanceAfter !== null, `${what}: the balance ${sender.balance} does not cover the payment`);
  const signed = JSON.parse(key.signAction(JSON.stringify(payment)));
  const submitted = await call("spq_submitTransaction", { transaction: signed.raw });
  check(submitted.hash === signed.hash, `${what}: the node names the transaction ${submitted.hash}, the signer ${signed.hash}`);
  const status = await included(signed.hash);
  const block = await call("spq_getBlock", { block_id: status.block_hash, bodies: true });
  const body = block.transactions[status.position];
  check(body.action === "transfers", `${what}: the block shows an action of ${body.action}`);
  check(
    (body.definition !== null) === (request.nonce === 0),
    `${what}: the block shows ${body.definition === null ? "no declaration" : "a declaration"} at nonce ${request.nonce}`,
  );
  check(body.sender === key.address && body.nonce === request.nonce, `${what}: the block shows another sender or nonce`);
  // What the block took from the sender: the amount, and its gas at the block's base price and
  // the priority fee. Equal to the preview's exactly when the node's gas is the previewed gas.
  const aboveBase = BigInt(request.price) - BigInt(block.base_price);
  const priorityFee = aboveBase < BigInt(request.priority) ? aboveBase : BigInt(request.priority);
  const fee = BigInt(preview.gas) * (BigInt(block.base_price) + priorityFee);
  const after = await call("spq_getAccount", { address: key.address });
  const taken = BigInt(sender.balance) - BigInt(after.balance);
  check(after.nonce === request.nonce + 1, `${what}: the sender's nonce is ${after.nonce}`);
  check(
    taken === amount + fee,
    `${what}: the block took ${taken}, and the amount with the fee of the previewed gas ${preview.gas} is ${amount + fee}`,
  );
  console.log(
    `ok  ${what}: nonce ${request.nonce}, body ${preview.bodyBytes} bytes, gas ${preview.gas}` +
      `${preview.declarationGas === null ? "" : ` (${preview.declarationGas} to declare)`}, block ${status.height}`,
  );
  return preview;
}

await init({ module_or_path: readFileSync(new URL("../signer-pkg/demo_wallet_signer_bg.wasm", import.meta.url)) });
const network = await call("spq_getNetwork");
check(network.tx_format === "action", `the node takes the "${network.tx_format}" transaction format`);
console.log(`network ${network.network_id}, ${network.scheme}, ${network.funded_accounts} funded accounts, API ${network.api_version}`);

// One of odd index has a guardian, which co-signs its transfers; the faucet is even, so its
// owner signs alone.
const faucetIndex = (network.funded_accounts - 1) & ~1;
const delays = network.delay_params;
const faucet = WalletKey.funded(
  BigInt(network.network_id),
  faucetIndex,
  network.scheme,
  BigInt(network.block_interval_secs),
  BigInt(delays.min_transfer_delay_seconds),
  BigInt(delays.max_transfer_delay_seconds),
);
const faucetState = await call("spq_getAccount", { address: faucet.address });
check(faucetState.exists && BigInt(faucetState.balance) > 0n, `funded account ${faucetIndex} holds nothing at ${faucet.address}`);
console.log(`ok  funded account ${faucetIndex} holds ${faucetState.balance} at ${faucet.address}`);

const seed = webcrypto.getRandomValues(new Uint8Array(seedLength(network.scheme)));
const own = WalletKey.fromSeed(network.scheme, `0x${Buffer.from(seed).toString("hex")}`);
const mint = await pay("mint to a new account", network, faucet, own.address, 10_000_000n);
const first = await pay("the account's first payment", network, own, faucet.address, 1_000n);
const second = await pay("the account's second payment", network, own, faucet.address, 1_000n);
check(first.declarationGas !== null && second.declarationGas === null, "only the first payment declares the account");
check(first.gas === second.gas + first.declarationGas, "the first payment costs the declaration more than the second");
// 20,000 of gas for the record the mint creates, whatever nonce the faucet is at.
check(mint.gas - (mint.declarationGas ?? 0) === second.gas + 20_000, "the mint costs a new record more than a payment");
console.log("ok  every payment was included at the gas the signer previewed");
