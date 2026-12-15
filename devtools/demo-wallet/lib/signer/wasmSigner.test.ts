/**
 * The built signer (signer-pkg/, from `npm run build:signer`) loaded as the browser loads it,
 * in Node: the JavaScript surface the worker calls, end to end. The Rust tests cover the rules;
 * this covers the bindings.
 */
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { beforeAll, describe, expect, it } from "vitest";

import { type TransactionView, type TransferRequest, paymentAction } from "./protocol";

const pkgDir = fileURLToPath(new URL("../../signer-pkg/", import.meta.url));
const wasmPath = `${pkgDir}demo_wallet_signer_bg.wasm`;

type Signer = typeof import("../../signer-pkg/demo_wallet_signer.js");
let signer: Signer;

beforeAll(async () => {
  if (!existsSync(wasmPath)) {
    throw new Error("signer-pkg/ is missing: run `npm run build:signer` first");
  }
  signer = await import("../../signer-pkg/demo_wallet_signer.js");
  await signer.default({ module_or_path: readFileSync(wasmPath) });
});

type Key = import("../../signer-pkg/demo_wallet_signer.js").WalletKey;

/** `request`, a payment the owner signs, signed by `key`. */
function signPayment(key: Key, request: Partial<TransferRequest>): string {
  return key.signAction(JSON.stringify(paymentAction(request as TransferRequest)));
}

/** What `request`, a payment the owner signs, costs `key`'s account. */
function previewPayment(key: Key, request: TransferRequest, newRecipients: string[], basePrice: string, balance: string): string {
  return key.previewAction(JSON.stringify(paymentAction(request)), JSON.stringify({ newRecipients, basePrice, balance }));
}

/** Funded account 450 of network 1 under SLH-BLAKE2s-128s, as the Rust tests pin it too. */
const FUNDED_450 = "0x9e9e145e840ca3d8bbade52673dad2a9d3c94d7fa82aa5f914acdc8fe35f29dc";

describe("the signer in WebAssembly", () => {
  it("derives funded account 450 at its key hash", () => {
    // The Rust test funded_account_test checks the derivation against addresses the devnet's
    // tests also pin; this pins the address the browser build derives (network 1,
    // SLH-BLAKE2s-128s), which the Rust test wallet_account_test pins too.
    const key = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    expect(key.address).toBe(FUNDED_450);
    expect(key.scheme).toBe("SLH-BLAKE2s-128s");
    expect(key.publicKey).toMatch(/^0x[0-9a-f]{64}$/);
    key.free();
  });

  it("derives within the scheme but assigns the policy by global funded index", () => {
    const blake = "SLH-BLAKE2s-128f";
    const sha = "SLH-DSA-SHA2-128f";
    const key = signer.WalletKey.funded(1n, 1, [blake, sha], 10n, 2n, 172_800n);
    const first = signer.WalletKey.funded(1n, 0, [blake], 10n, 2n, 172_800n);
    const second = signer.WalletKey.funded(1n, 0, [sha], 10n, 2n, 172_800n);
    expect(key.scheme).toBe(sha);
    expect(key.address).toBe(second.address);
    expect(key.guardian).toBe(first.address);
    for (const list of [[], [sha, blake], [sha, sha]]) {
      expect(() => signer.WalletKey.funded(1n, 0, list, 10n, 2n, 172_800n)).toThrow(/increasing tag order/);
    }
    key.free();
    first.free();
    second.free();
  });

  it("signs a payment that decodes back as an action of transfers with a valid signature", () => {
    const key = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const recipient = "0x" + "5a".repeat(32);
    const request = {
      network: 1,
      nonce: 3,
      price: "2",
      priority: "1",
      transfers: [{ recipient, amount: "250000" }],
    };
    const signed = JSON.parse(signPayment(key, request));
    // 83 fixed bytes, the list's count, one transfer of 48 and the byte that says no metadata.
    expect(signed.bodyBytes).toBe(133);
    expect(signed.transactionBytes).toBe(signed.raw.length / 2 - 1);
    const view = JSON.parse(signer.decodeTransaction(signed.raw));
    // Typed as the page reads it: a field the signer's JSON lacks, or names otherwise, fails
    // the type check here and the comparison at run time.
    const expected: TransactionView = {
      hash: signed.hash,
      version: 1,
      network: 1,
      sender: FUNDED_450,
      nonce: 3,
      price: "2",
      priority: "1",
      signerSet: "owner",
      action: "transfers",
      transfers: [{ recipient, amount: "250000" }],
      change: null,
      alertLevel: null,
      metadata: null,
      owner: {
        scheme: "SLH-BLAKE2s-128s",
        publicKey: key.publicKey,
        keyHash: expect.stringMatching(/^0x[0-9a-f]{64}$/),
        signatureBytes: 7856,
      },
      custody: null,
      signaturesVerify: true,
      bodyBytes: 133,
      transactionBytes: signed.transactionBytes,
    };
    expect(view).toEqual(expected);
    key.free();
  });

  it("signs a payment with the metadata its request names, which decodes back with it", () => {
    const key = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const metadata = "0x404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f";
    const request = {
      network: 1,
      nonce: 3,
      price: "2",
      priority: "1",
      transfers: [{ recipient: "0x" + "5a".repeat(32), amount: "250000" }],
    };
    const without = JSON.parse(signPayment(key, request));
    const signed = JSON.parse(signPayment(key, { ...request, metadata }));
    // 32 more bytes of body, and another transaction.
    expect(signed.bodyBytes).toBe(165);
    expect(signed.hash).not.toBe(without.hash);
    const view = JSON.parse(signer.decodeTransaction(signed.raw));
    expect(view).toMatchObject({ hash: signed.hash, metadata, signaturesVerify: true, bodyBytes: 165 });
    // It costs the gas of its 32 bytes, 16 each, and nothing else.
    const preview = JSON.parse(previewPayment(key, { ...request, metadata }, [], "1", "1000000"));
    expect(preview).toMatchObject({ bodyBytes: 165, gas: 53_128 + 32 * 16, leastGas: 53_640 });
    // What is not 32 bytes of hex is refused before anything is signed.
    expect(() => signPayment(key, { ...request, metadata: metadata.slice(0, -2) })).toThrow(/metadata/);
    key.free();
  });

  it("signs an account's first payment with the original key", () => {
    const key = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const request = {
      network: 1,
      nonce: 0,
      price: "2",
      priority: "1",
      transfers: [{ recipient: "0x" + "5a".repeat(32), amount: "250000" }],
    };
    const signed = JSON.parse(signPayment(key, request));
    expect(signed.bodyBytes).toBe(133);
    const view = JSON.parse(signer.decodeTransaction(signed.raw));
    expect(view).toMatchObject({ sender: FUNDED_450, nonce: 0, signaturesVerify: true, bodyBytes: 133 });
    expect(view.owner.keyHash).toBe(FUNDED_450);
    key.free();
  });

  it("signs for the network the request names", () => {
    const key = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const request = { network: 1, nonce: 3, price: "2", priority: "1", transfers: [{ recipient: "0x" + "5a".repeat(32), amount: "1" }] };
    const onNetwork1 = JSON.parse(signPayment(key, request));
    const onNetwork7 = JSON.parse(signPayment(key, { ...request, network: 7 }));
    expect(JSON.parse(signer.decodeTransaction(onNetwork7.raw)).network).toBe(7);
    // The network is part of what is signed, so it changes the hash.
    expect(onNetwork7.hash).not.toBe(onNetwork1.hash);
    expect(() => signPayment(key, { ...request, network: undefined })).toThrow("missing field `network`");
    key.free();
  });

  it("signs a transaction to several recipients, one repeated, that decodes back in order", () => {
    const key = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const first = "0x" + "5a".repeat(32);
    const second = "0x" + "6b".repeat(32);
    const transfers = [
      { recipient: first, amount: "1000" },
      { recipient: second, amount: "20" },
      { recipient: first, amount: "3" },
    ];
    const request = { network: 1, nonce: 4, price: "2", priority: "1", transfers };
    const signed = JSON.parse(signPayment(key, request));
    // 133 bytes for one transfer, and 48 for each more: a 32-byte recipient and a 16-byte amount.
    expect(signed.bodyBytes).toBe(229);
    const view = JSON.parse(signer.decodeTransaction(signed.raw));
    expect(view).toMatchObject({ hash: signed.hash, sender: key.address, nonce: 4, transfers, signaturesVerify: true });
    // The gas of one transfer (53,128) with two more balance changes (500 each), 96 more body
    // bytes (16 each) and one new account (20,000), counted once though it is paid twice.
    const preview = JSON.parse(previewPayment(key, request, [first], "1", "1000000"));
    expect(preview.gas).toBe(53_128 + 2 * 500 + 96 * 16 + 20_000);
    expect(preview.totalAmount).toBe("1023");
    key.free();
  });

  it("prices first and later payments at the same gas", () => {
    const key = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const recipient = "0x" + "22".repeat(32);
    const request = { network: 1, nonce: 5, price: "2", priority: "1", transfers: [{ recipient, amount: "1000" }] };
    // 50,000 for the signature, 133 x 16 for the body and 2 x 500 for the balance changes.
    expect(JSON.parse(previewPayment(key, request, [], "1", "1000000"))).toEqual({
      // Account 450 starts with no transfer delay.
      waits: false,
      bodyBytes: 133,
      gas: 53_128,
      leastGas: 53_128,
      // ledger_core's bound at this account's one signature, in any state: a new record for the
      // recipient, and the row of a transfer that waits, which this account, with no delay and
      // no watchtowers, never does.
      maxGas: 53_128 + 20_000 + 20_000,
      totalAmount: "1000",
      maxFee: "106256",
      feeAtBasePrice: "106256",
      burnedAtBasePrice: "53128",
      tipAtBasePrice: "53128",
      balanceAfter: "892744",
    });
    // And 20,000 for the recipient's new record.
    const creating = JSON.parse(previewPayment(key, request, [recipient], "1", "1000000"));
    expect(creating.gas).toBe(73_128);
    expect(creating.maxFee).toBe("146256");
    expect(creating.balanceAfter).toBe("852744");
    const first = JSON.parse(previewPayment(key, { ...request, nonce: 0 }, [], "1", "1000000"));
    expect(first).toMatchObject({ bodyBytes: 133, gas: 53_128, leastGas: 53_128, maxGas: 93_128 });
    key.free();
  });

  it("co-signs a transfer of a funded account of odd index with its guardian, account 0", () => {
    const even = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const odd = signer.WalletKey.funded(1n, 451, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const account0 = signer.WalletKey.funded(1n, 0, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    expect(even.guardian).toBeUndefined();
    expect(odd.guardian).toBe(account0.address);
    const request = {
      network: 1,
      nonce: 0,
      price: "2",
      priority: "1",
      signerSet: "both",
      action: { kind: "transfers", transfers: [{ recipient: "0x" + "22".repeat(32), amount: "5" }] },
    };
    expect(() => odd.signAction(JSON.stringify(request))).toThrow("the signer set needs the guardian's key");
    const signed = JSON.parse(odd.coSignAction(JSON.stringify(request), account0));
    const view: TransactionView = JSON.parse(signer.decodeTransaction(signed.raw));
    expect(view).toMatchObject({ sender: odd.address, signerSet: "both", signaturesVerify: true });
    expect(view.owner?.publicKey).toBe(odd.publicKey);
    expect(view.custody?.publicKey).toBe(account0.publicKey);
    // The guardian's key stays usable: coSignAction borrows it.
    expect(account0.address).toMatch(/^0x[0-9a-f]{64}$/);
    for (const key of [even, odd, account0]) key.free();
  });

  it("signs a config change, a recovery and an alert that decode back as such", () => {
    const owner = signer.WalletKey.funded(1n, 451, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const account0 = signer.WalletKey.funded(1n, 0, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const base = { network: 1, nonce: 3, price: "2", priority: "1" };
    const newKey = "0x" + "44".repeat(32);
    const change = JSON.parse(
      owner.signAction(
        JSON.stringify({ ...base, signerSet: "owner", action: { kind: "changeDefinition", change: { transferDelaySeconds: 600, ownerDelaySeconds: 600 } } }),
      ),
    );
    expect(JSON.parse(signer.decodeTransaction(change.raw))).toMatchObject({
      action: "change_definition",
      signerSet: "owner",
      change: { transferDelaySeconds: 600, ownerDelaySeconds: 600, keyHashes: null, guardian: null },
      signaturesVerify: true,
    });
    // The guardian signs a recovery alone, for the account it names.
    const recovery = JSON.parse(
      account0.signAction(
        JSON.stringify({ ...base, signerSet: "guardian", sender: owner.address, action: { kind: "changeDefinition", change: { keyHashes: [newKey] } } }),
      ),
    );
    expect(JSON.parse(signer.decodeTransaction(recovery.raw))).toMatchObject({
      sender: owner.address,
      signerSet: "guardian",
      change: { keyHashes: [newKey] },
      owner: null,
      custody: { publicKey: account0.publicKey },
      signaturesVerify: true,
    });
    const alert = JSON.parse(account0.signAction(JSON.stringify({ ...base, signerSet: "owner", action: { kind: "alert", level: 2 } })));
    expect(JSON.parse(signer.decodeTransaction(alert.raw))).toMatchObject({ sender: account0.address, action: "alert", alertLevel: 2 });
    expect(() => account0.signAction(JSON.stringify({ ...base, signerSet: "owner", action: { kind: "alert", level: 4 } }))).toThrow(
      "alert level 4, above the highest, 3",
    );
    for (const key of [owner, account0]) key.free();
  });

  it("prices a co-signed transfer with the guardian's signature, and one that waits with its row", () => {
    const odd = signer.WalletKey.funded(1n, 451, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const guardianDefinition = {
      keyHashes: ["0x" + "11".repeat(32)],
      threshold: 1,
      transferDelaySeconds: 0,
      ownerDelaySeconds: 0,
      recoveryDelaySeconds: null,
      watchtowers: [],
      guardian: null,
    };
    const request = {
      network: 1,
      nonce: 5,
      price: "2",
      priority: "1",
      signerSet: "both",
      action: { kind: "transfers", transfers: [{ recipient: "0x" + "22".repeat(32), amount: "1000" }] },
    };
    const gas = (context: object) => JSON.parse(odd.previewAction(JSON.stringify(request), JSON.stringify(context))).gas;
    const paysNow = gas({ guardianDefinition, waits: false, basePrice: "1", balance: "1000000" });
    // A payment of one transfer (53,128) and a second signature (50,000).
    expect(paysNow).toBe(103_128);
    const waits = gas({ guardianDefinition, waits: true, basePrice: "1", balance: "1000000" });
    // Its row of the queue, and the record the row pays for its one new recipient.
    expect(waits).toBe(paysNow + 20_000);
    expect(gas({ guardianDefinition, basePrice: "1", balance: "1000000" })).toBe(paysNow);
    const change = JSON.parse(odd.setupChange());
    expect(change).toMatchObject({ guardian: { set: odd.guardian }, transferDelaySeconds: 100, ownerDelaySeconds: 100 });
    const definition = { ...guardianDefinition, guardian: odd.guardian, transferDelaySeconds: 100, ownerDelaySeconds: 100 };
    expect(gas({ definition, guardianDefinition, basePrice: "1", balance: "1000000" })).toBe(waits);
    expect(() => gas({ basePrice: "1", balance: "1000000" })).toThrow("the guardian's definition is needed to count its signatures");
    odd.free();
  });

  it("keeps the same address when the setup delay changes", () => {
    // Funded account 1 of a devnet of the standard delays (3 minutes to 2 days) at 60-second
    // blocks: the address the devnet's chain_params_test pins too.
    const standard = signer.WalletKey.funded(1n, 1, ["SLH-BLAKE2s-128s"], 60n, 180n, 172_800n);
    expect(standard.address).toBe("0x744da027e2d9fa49c926c03359a3d76fb7e436e98b929c8a9a6ab9d70d7c30cb");
    const short = signer.WalletKey.funded(1n, 1, ["SLH-BLAKE2s-128s"], 60n, 2n, 172_800n);
    expect(short.address).toBe(standard.address);
    expect(JSON.parse(short.setupChange()).transferDelaySeconds).toBe(2);
    expect(JSON.parse(standard.setupChange()).transferDelaySeconds).toBe(180);
    expect(() => signer.WalletKey.funded(1n, 1, ["SLH-BLAKE2s-128s"], 60n, 172_801n, 172_800n)).toThrow(
      "a shortest transfer delay of 172801 s is above the longest, 172800 s",
    );
    expect(() => signer.WalletKey.funded(1n, 1, ["SLH-BLAKE2s-128s"], 60n, 180n, 31_536_001n)).toThrow(
      "a longest transfer delay of 31536001 s is above 31536000 s, the longest any network allows",
    );
    for (const key of [standard, short]) key.free();
  });

  it("refuses a malformed request with the reason", () => {
    const key = signer.WalletKey.funded(1n, 450, ["SLH-BLAKE2s-128s"], 10n, 2n, 172_800n);
    const request = { network: 1, nonce: 0, price: "2", priority: "1", transfers: [{ recipient: "0x12", amount: "5" }] };
    expect(() => signPayment(key, request)).toThrow(
      "recipient of transfer 0: the hex is 1 bytes long, not 32",
    );
    expect(() => previewPayment(key, request, [], "1", "10")).toThrow(
      "recipient of transfer 0: the hex is 1 bytes long, not 32",
    );
    const valid = { ...request, transfers: [{ recipient: "0x" + "22".repeat(32), amount: "5" }] };
    expect(() => previewPayment(key, valid, ["0x12"], "1", "10")).toThrow(
      "the hex is 1 bytes long, not 32",
    );
    const seventeen = Array.from({ length: 17 }, () => "0x" + "22".repeat(32));
    expect(() => previewPayment(key, valid, seventeen, "1", "10")).toThrow(
      "17 new recipients, above the 16 a transaction pays",
    );
    expect(() => signer.WalletKey.funded(1n, 450, ["RSA-2048"], 10n, 2n, 172_800n)).toThrow("no signature scheme is named RSA-2048");
    key.free();
  });

  it("gives the block gas limit of ledger_core", () => {
    expect(signer.blockGasLimit()).toBe(30_000_000n);
  });

  it("makes the account of a seed the browser drew, as the native build does", () => {
    // The same seed and address as the signer's Rust test wallet_account_test, so both builds agree.
    const key = signer.WalletKey.fromSeed("SLH-BLAKE2s-128s", "0x" + "09".repeat(48));
    expect(key.address).toBe("0x507c0a92ac9351f68aaa481d154fd15e62c8a7df7e32ef066e66d850f2ed9eda");
    key.free();
    expect(signer.seedLength("SLH-BLAKE2s-128s")).toBe(48);
    expect(signer.seedLength("SLH-DSA-SHA2-128s")).toBe(48);
    expect(() => signer.WalletKey.fromSeed("SLH-BLAKE2s-128s", "0x" + "09".repeat(47))).toThrow(
      "a SLH-BLAKE2s-128s seed is 48 bytes, and this one is 47",
    );
  });

  it("refuses to decode more hex than the largest transaction, and bytes that are not one", () => {
    expect(() => signer.decodeTransaction("0x" + "00".repeat(100_000))).toThrow(/^the hex is longer than \d+ bytes$/);
    expect(() => signer.decodeTransaction("0x00")).toThrow();
  });
});
