#!/usr/bin/env node
// Checks the built signer (signer-pkg/, from `pnpm run build:signer`) against a running devnet:
// it signs five payments, three config changes and an alert as the wallet does, submits each to the node API
// and follows it into a block, and checks that the node charged exactly the gas the signer
// previewed.
//
//   1. a mint: the devnet's last funded account of even index, which signs alone, pays an account
//      made here, which has no record;
//   2. that account's first payment;
//   3. its second payment at the same cost;
//   4. a payment of the funded account of odd index beside the faucet, which the owner signs and
//      its guardian, funded account 0, co-signs: the block takes its fee, and its transfer waits
//      out the account's transfer delay in the queue;
//   5. a config change of that account that sets nothing, co-signed: it cancels the transfer,
//      which the node then reports dropped, and waits the account's transfer delay;
//   6. a config change of the account made here, which has no owner delay: the owner delay it
//      sets and the watchtower it follows are in force from its block on;
//   7. an alert of that watchtower, a funded account of even index, one level above its active
//      alert or level 1: the account records it, until its step after it was first raised,
//      rounded up to the network's time grid;
//   8. a payment of the account made here while the alert is active: though the account has no
//      transfer delay, its transfer waits at least the alert's step in the queue.
//
//   node scripts/verify-devnet.mjs [node API URL, default http://127.0.0.1:9545/v0]
//
// The devnet's transaction simulator must leave alone the accounts this script signs for: the
// faucet, the odd account beside it and the watchtower, one of the three even accounts below the
// faucet. So TX_SIMULATOR_ACCOUNTS is at most the lowest watchtower's index,
// ((funded - 1) & ~1) - 6: 504 of 512, 248 of 256. Otherwise the simulator races this script for
// their nonces.
import { webcrypto } from "node:crypto";
import { readFileSync } from "node:fs";

import { networkSchemes } from "../lib/networkSchemes.mjs";
import init, { WalletKey, seedLength } from "../signer-pkg/demo_wallet_signer.js";

const url = process.argv[2] ?? "http://127.0.0.1:9545/v0";
const WALLET_TX_VERSION = 1;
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
    price: offeredPrice(tip.next_base_price),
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
  const { status, body } = await submitAndCheck(what, key, sender, request, signed, preview.gas, amount);
  check(body.action === "transfers", `${what}: the block shows an action of ${body.action}`);
  console.log(`ok  ${what}: nonce ${request.nonce}, body ${preview.bodyBytes} bytes, gas ${preview.gas}, block ${status.height}`);
  return preview;
}

/**
 * Submits `signed`, the transaction of `request` from the account of `key`, which `sender` read
 * before it, and waits for its block. Checks that the block shows its sender and nonce, that the
 * nonce moved, and that the account paid `amount` and the fee of `gas`, the previewed gas, at
 * the block's base price and the priority fee: equal exactly when the node's gas is the
 * previewed gas. Returns its status, its block and its body there.
 */
async function submitAndCheck(what, key, sender, request, signed, gas, amount) {
  const { status, block } = await settleAction(what, key.address, sender, request, gas, signed, amount);
  const body = block.transactions[status.position];
  check(body.sender === key.address && body.nonce === request.nonce, `${what}: the block shows another sender or nonce`);
  return { status, block, body };
}

/** A definition as the node gives it, in the signer's shape. */
function definitionView(definition) {
  return {
    keyHashes: definition.key_hashes,
    threshold: definition.threshold,
    transferDelaySeconds: definition.transfer_delay_seconds,
    ownerDelaySeconds: definition.owner_delay_seconds,
    recoveryDelaySeconds: definition.recovery_delay_seconds,
    watchtowers: definition.watchtowers,
    guardian: definition.guardian,
  };
}

/**
 * Pays `amount` from the account of `key` to `recipient`, which has a record, signed by its owner
 * and co-signed by `guardian`, and checks that the block queued the transfer and took the fee of
 * the previewed gas alone. Returns the preview.
 */
async function coSignedPay(what, network, key, guardian, recipient, amount) {
  const guardianState = await call("spq_getAccount", { address: guardian.address });
  const initial = await call("spq_getAccount", { address: key.address });
  if (initial.nonce === 0) {
    const tip = await call("spq_getTip");
    const request = {
      network: network.network_id,
      nonce: 0,
      price: offeredPrice(tip.next_base_price),
      priority: "1",
      signerSet: "owner",
      action: { kind: "changeDefinition", change: JSON.parse(key.setupChange()) },
    };
    const context = { definition: definitionView(initial.config.in_force), basePrice: tip.next_base_price, balance: initial.balance };
    const preview = JSON.parse(key.previewAction(JSON.stringify(request), JSON.stringify(context)));
    const signed = JSON.parse(key.signAction(JSON.stringify(request)));
    await submitAndCheck("install guardian", key, initial, request, signed, preview.gas, 0n);
  }
  const [tip, sender] = await Promise.all([call("spq_getTip"), call("spq_getAccount", { address: key.address })]);
  const request = {
    network: network.network_id,
    nonce: sender.nonce,
    price: offeredPrice(tip.next_base_price),
    priority: "1",
    signerSet: "both",
    action: { kind: "transfers", transfers: [{ recipient, amount: amount.toString() }] },
  };
  const context = {
    definition: definitionView(sender.config.in_force),
    guardianDefinition: definitionView(guardianState.config.in_force),
    basePrice: tip.next_base_price,
    balance: sender.balance,
  };
  const preview = JSON.parse(key.previewAction(JSON.stringify(request), JSON.stringify(context)));
  check(preview.waits, `${what}: the signer prices a transfer that does not wait`);
  check(preview.balanceAfter !== null, `${what}: the balance ${sender.balance} does not cover the payment`);
  const signed = JSON.parse(key.coSignAction(JSON.stringify(request), guardian));
  // The block takes the fee alone: the amount moves at the release.
  const { status, block } = await submitAndCheck(what, key, sender, request, signed, preview.gas, 0n);
  check(status.delayed?.state === "waiting", `${what}: its delayed transfer is ${JSON.stringify(status.delayed)}`);
  check(
    status.delayed.release_time > block.timestamp,
    `${what}: it is released at ${status.delayed.release_time}, not after its block's ${block.timestamp}`,
  );
  console.log(
    `ok  ${what}: nonce ${request.nonce}, gas ${preview.gas}, block ${status.height}, ` +
      `released at ${status.delayed.release_time}, ${status.delayed.release_time - block.timestamp} s after its block`,
  );
  return { preview, hash: signed.hash };
}

/**
 * Submits `signed`, the transaction of `request` from the account at `address` (read as `sender`
 * before), and waits for its block. Checks that the nonce moved by one and that the account paid
 * `amount` (0 when left out) and the fee of `gas`, the previewed gas, at the block's base price
 * and the priority fee: equal exactly when the node's gas is the previewed gas. Returns its
 * status, its block and the account after it. `inBlock`, if given, checks the block first.
 */
async function settleAction(what, address, sender, request, gas, signed, amount = 0n, inBlock = undefined) {
  const submitted = await call("spq_submitTransaction", { transaction: signed.raw });
  check(submitted.hash === signed.hash, `${what}: the node names the transaction ${submitted.hash}, the signer ${signed.hash}`);
  const status = await included(signed.hash);
  const block = await call("spq_getBlock", { block_id: status.block_hash, bodies: true });
  const body = block.transactions[status.position];
  check(body.version === WALLET_TX_VERSION, `${what}: expected transaction version ${WALLET_TX_VERSION}, got ${body.version}`);
  inBlock?.(block);
  const aboveBase = BigInt(request.price) - BigInt(block.base_price);
  const priorityFee = aboveBase < BigInt(request.priority) ? aboveBase : BigInt(request.priority);
  const fee = BigInt(gas) * (BigInt(block.base_price) + priorityFee);
  const after = await call("spq_getAccount", { address });
  const taken = BigInt(sender.balance) - BigInt(after.balance);
  check(after.nonce === request.nonce + 1, `${what}: the sender's nonce is ${after.nonce}`);
  check(
    taken === amount + fee,
    `${what}: the block took ${taken}, and ${amount} with the fee ${fee} of the previewed gas ${gas} is ${amount + fee}`,
  );
  return { status, block, after };
}

/**
 * Signs `request` with `key` alone, priced with `context`, submits it and follows it into a
 * block; checks the block took the fee of the previewed gas and moved the nonce by one, and
 * returns the preview, the status, the block and the account after it. `inBlock`, if given,
 * checks the block before the fee.
 */
async function sendAction(what, key, request, context, inBlock = undefined) {
  const sender = await call("spq_getAccount", { address: key.address });
  const preview = JSON.parse(key.previewAction(JSON.stringify(request), JSON.stringify(context)));
  check(preview.balanceAfter !== null, `${what}: the balance ${sender.balance} does not cover it`);
  const signed = JSON.parse(key.signAction(JSON.stringify(request)));
  const { status, block, after } = await settleAction(what, key.address, sender, request, preview.gas, signed, 0n, inBlock);
  return { preview, status, block, after };
}

/**
 * The price the wallet offers at the base price `nextBasePrice` (a decimal string): twice it, and
 * at least 1, which outbids a pool transaction priced at 0. The wallet's `offeredPrice`.
 */
function offeredPrice(nextBasePrice) {
  return (BigInt(nextBasePrice) * 2n || 1n).toString();
}

/** `requestedAt` plus `delaySeconds`, rounded up to the grid: the node's due time. */
function dueTime(requestedAt, delaySeconds, gridSeconds) {
  return delaySeconds === 0 ? requestedAt : Math.ceil((requestedAt + delaySeconds) / gridSeconds) * gridSeconds;
}

/**
 * Sends `change` (the signer's `ChangeView`, `null` for a field it leaves) from the account of
 * `key`, signed by its owner and, with `guardian`, co-signed by it; checks the block took the fee
 * of the previewed gas, and returns the account after it.
 */
async function changeConfig(what, network, key, guardian, change) {
  const [tip, sender] = await Promise.all([call("spq_getTip"), call("spq_getAccount", { address: key.address })]);
  check(sender.config !== null, `${what}: the node reported no config for the account`);
  const guardianState = guardian === undefined ? undefined : await call("spq_getAccount", { address: guardian.address });
  const request = {
    network: network.network_id,
    nonce: sender.nonce,
    price: offeredPrice(tip.next_base_price),
    priority: "1",
    signerSet: guardian === undefined ? "owner" : "both",
    action: { kind: "changeDefinition", change },
  };
  const context = {
    definition: definitionView(sender.config.in_force),
    ...(guardianState === undefined ? {} : { guardianDefinition: definitionView(guardianState.config.in_force) }),
    basePrice: tip.next_base_price,
    balance: sender.balance,
  };
  const preview = JSON.parse(key.previewAction(JSON.stringify(request), JSON.stringify(context)));
  check(!preview.waits && preview.totalAmount === "0", `${what}: the signer prices a change as transfers`);
  const signed = JSON.parse(
    guardian === undefined ? key.signAction(JSON.stringify(request)) : key.coSignAction(JSON.stringify(request), guardian),
  );
  const { status, block, after } = await settleAction(what, key.address, sender, request, preview.gas, signed);
  check(
    after.config.cancel_count === sender.config.cancel_count + 1,
    `${what}: the cancel count went from ${sender.config.cancel_count} to ${after.config.cancel_count}`,
  );
  console.log(`ok  ${what}: nonce ${request.nonce}, gas ${preview.gas}, block ${status.height}`);
  return { after, block };
}

await init({ module_or_path: readFileSync(new URL("../signer-pkg/demo_wallet_signer_bg.wasm", import.meta.url)) });
const network = await call("spq_getNetwork");
check(
  Array.isArray(network.tx_versions) && network.tx_versions.includes(WALLET_TX_VERSION),
  `the node must accept transaction version ${WALLET_TX_VERSION}, got ${JSON.stringify(network.tx_versions)}`,
);
const schemes = networkSchemes(network.schemes);
check(schemes !== undefined, "expected increasing, supported signature scheme IDs");
console.log(`network ${network.network_id}, ${schemes.join(", ")}, ${network.funded_accounts} funded accounts, API ${network.api_version}`);

// One of odd index has a guardian, which co-signs its transfers; the faucet is even, so its
// owner signs alone.
const faucetIndex = (network.funded_accounts - 1) & ~1;
const delays = network.delay_params;
const faucet = WalletKey.funded(
  BigInt(network.network_id),
  faucetIndex,
  schemes,
  BigInt(network.block_interval_secs),
  BigInt(delays.min_transfer_delay_seconds),
  BigInt(delays.max_transfer_delay_seconds),
);
const faucetState = await call("spq_getAccount", { address: faucet.address });
check(faucetState.exists && BigInt(faucetState.balance) > 0n, `funded account ${faucetIndex} holds nothing at ${faucet.address}`);
console.log(`ok  funded account ${faucetIndex} holds ${faucetState.balance} at ${faucet.address}`);

const seed = webcrypto.getRandomValues(new Uint8Array(seedLength(schemes[0])));
const own = WalletKey.fromSeed(schemes[0], `0x${Buffer.from(seed).toString("hex")}`);
const mint = await pay("mint to a new account", network, faucet, own.address, 10_000_000n);
const first = await pay("the account's first payment", network, own, faucet.address, 1_000n);
const second = await pay("the account's second payment", network, own, faucet.address, 1_000n);
check(first.gas === second.gas, "first and second payments must cost the same");
// 20,000 of gas for the record the mint creates, whatever nonce the faucet is at.
check(mint.gas === second.gas + 20_000, "the mint costs a new record more than a payment");

const oddIndex = faucetIndex + 1 < network.funded_accounts ? faucetIndex + 1 : faucetIndex - 1;
const fundedKey = (index) =>
  WalletKey.funded(
    BigInt(network.network_id),
    index,
    schemes,
    BigInt(network.block_interval_secs),
    BigInt(delays.min_transfer_delay_seconds),
    BigInt(delays.max_transfer_delay_seconds),
  );
const odd = fundedKey(oddIndex);
const account0 = fundedKey(0);
check(odd.guardian === account0.address, `funded account ${oddIndex} names ${odd.guardian} as its guardian, not account 0`);
const delayed = await coSignedPay(
  `funded account ${oddIndex}, co-signed by account 0`,
  network,
  odd,
  account0,
  faucet.address,
  1_000n,
);

const NO_CHANGE = {
  keyHashes: null,
  threshold: null,
  transferDelaySeconds: null,
  ownerDelaySeconds: null,
  recoveryDelay: null,
  watchtowers: null,
  guardian: null,
};
const cancel = await changeConfig(`funded account ${oddIndex} cancels its waiting transfer`, network, odd, account0, NO_CHANGE);
const canceled = (await call("spq_getTransactionStatus", { hash: delayed.hash })).delayed;
check(
  canceled?.state === "dropped" && canceled.reason === "canceled",
  `the canceled transfer is ${JSON.stringify(canceled)}`,
);
const pendingCancel = cancel.after.config.pending_change;
check(
  pendingCancel?.signer_set === "both" && pendingCancel.due === false && cancel.after.config.transfers_blocked,
  `the cancel waits, and blocks the account's transfers: ${JSON.stringify(cancel.after.config)}`,
);
check(
  pendingCancel.own_due_time >= cancel.block.timestamp + cancel.after.config.in_force.transfer_delay_seconds,
  `the cancel is due at ${pendingCancel.own_due_time}, before its block's ${cancel.block.timestamp} and the transfer delay`,
);
console.log(`ok  the transfer is dropped as canceled, and the account's transfers wait until ${pendingCancel.own_due_time}`);

const watchtower = delays.watchtowers[0];
check(watchtower !== undefined, "the network lists no watchtower");
const changed = await changeConfig("the account made here follows a watchtower", network, own, undefined, {
  ...NO_CHANGE,
  ownerDelaySeconds: 60,
  watchtowers: [watchtower],
});
const inForce = changed.after.config.in_force;
check(
  inForce.owner_delay_seconds === 60 && inForce.watchtowers.length === 1 && inForce.watchtowers[0] === watchtower,
  `with no owner delay the change is in force at once, and the config in force is ${JSON.stringify(inForce)}`,
);

// The watchtower is a funded account of even index, below the faucet.
let towerIndex = faucetIndex - 2;
while (towerIndex >= 0 && fundedKey(towerIndex).address !== watchtower) towerIndex -= 2;
check(towerIndex >= 0, `no funded account of even index is the watchtower ${watchtower}`);
const tower = fundedKey(towerIndex);
const [alertTip, towerBefore] = await Promise.all([call("spq_getTip"), call("spq_getAccount", { address: tower.address })]);
// A run before this one may have left an alert active: this one rises above it.
const activeBefore =
  towerBefore.alert !== null && towerBefore.alert !== undefined && towerBefore.config?.timestamp < towerBefore.alert.expires_at
    ? towerBefore.alert
    : undefined;
const level = (activeBefore?.level ?? 0) + 1;
check(
  level <= delays.alert_delays_seconds.length,
  `the watchtower's alert is at its top level until ${activeBefore?.expires_at}: run again after that`,
);
const step = delays.alert_delays_seconds[level - 1];
const raised = await sendAction(
  `funded account ${towerIndex}, a watchtower, raises an alert`,
  tower,
  {
    network: network.network_id,
    nonce: towerBefore.nonce,
    price: offeredPrice(alertTip.next_base_price),
    priority: "1",
    signerSet: "owner",
    action: { kind: "alert", level },
  },
  {
    ...(towerBefore.config === null ? {} : { definition: definitionView(towerBefore.config.in_force) }),
    basePrice: alertTip.next_base_price,
    balance: towerBefore.balance,
  },
);
// The node keeps an alert's first raise only while it is active at the raising block's time.
const raisedAt =
  activeBefore !== undefined && raised.block.timestamp < activeBefore.expires_at
    ? activeBefore.raised_at
    : raised.block.timestamp;
const alert = raised.after.alert;
check(
  alert?.level === level &&
    alert.raised_at === raisedAt &&
    alert.expires_at === dueTime(raisedAt, step, delays.time_grid_seconds),
  `the watchtower records the alert ${JSON.stringify(alert)}, not level ${level} raised at ${raisedAt} for ${step} s`,
);
console.log(
  `ok  the watchtower raised level ${level}: gas ${raised.preview.gas}, block ${raised.status.height}, until ${alert.expires_at}`,
);

const [followerTip, follower] = await Promise.all([call("spq_getTip"), call("spq_getAccount", { address: own.address })]);
// The node applies the alert as it stands at the transfer's block. One that ends within a few
// block intervals may be over by then, and the transfer would be paid at once: not this check.
const alertLeft = alert.expires_at - follower.config.timestamp;
if (alertLeft < 4 * network.block_interval_secs) {
  // Not a pass: the run checked everything but the follower's wait, and exits with 2 to say so.
  console.log(`--  the alert ends in ${alertLeft} s, too soon to check a follower's wait: run again after it ends`);
  process.exitCode = 2;
} else {
  // The wallet passes `waits`: the signer reads only the definition, which has no transfer delay.
  const followed = await sendAction(
    "the account made here pays while its watchtower's alert is active",
    own,
    {
      network: network.network_id,
      nonce: follower.nonce,
      price: offeredPrice(followerTip.next_base_price),
      priority: "1",
      signerSet: "owner",
      action: { kind: "transfers", transfers: [{ recipient: faucet.address, amount: "1000" }] },
    },
    {
      definition: definitionView(follower.config.in_force),
      waits: true,
      basePrice: followerTip.next_base_price,
      balance: follower.balance,
    },
    (block) =>
      check(
        block.timestamp < alert.expires_at,
        `the alert ended at ${alert.expires_at}, before the follower's block at ${block.timestamp}: run again`,
      ),
  );
  const queued = followed.status.delayed;
  check(
    queued?.state === "waiting" && queued.release_time >= followed.block.timestamp + step,
    `the follower's transfer is ${JSON.stringify(queued)}, not waiting ${step} s from its block's ${followed.block.timestamp}`,
  );
  console.log(
    `ok  the follower's transfer waits until ${queued.release_time}, ${queued.release_time - followed.block.timestamp} s after its block`,
  );
  console.log("ok  every payment, change and alert was included at the gas the signer previewed");
}
