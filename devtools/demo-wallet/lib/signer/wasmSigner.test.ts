/**
 * The built signer (signer-pkg/, from `npm run build:signer`) loaded as the browser loads it,
 * in Node: the JavaScript surface the worker calls, end to end. The Rust tests cover the rules;
 * this covers the bindings.
 */
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { beforeAll, describe, expect, it } from "vitest";

import { type DeclarationView, type TransactionView, type TransferRequest, paymentAction } from "./protocol";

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
const FUNDED_450 = "0x9dedb80fbc738547153e7ed1fc45bc7c3d6f5745062371d578b9fc32c8ec73b6";

describe("the signer in WebAssembly", () => {
  it("derives funded account 450 at the address of its declaration", () => {
    // The Rust test funded_account_test checks the derivation against addresses the devnet's
    // tests also pin; this pins the address the browser build derives (network 1,
    // SLH-BLAKE2s-128s), which the Rust test wallet_account_test pins too.
    const key = signer.WalletKey.funded(1n, 450, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
    expect(key.address).toBe(FUNDED_450);
    expect(key.scheme).toBe("SLH-BLAKE2s-128s");
    expect(key.publicKey).toMatch(/^0x[0-9a-f]{64}$/);
    key.free();
  });

  it("signs a payment that decodes back as an action of transfers with a valid signature", () => {
    const key = signer.WalletKey.funded(1n, 450, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
    const recipient = "0x" + "5a".repeat(32);
    const request = {
      network: 1,
      nonce: 3,
      price: "2",
      priority: "1",
      transfers: [{ recipient, amount: "250000" }],
    };
    const signed = JSON.parse(signPayment(key, request));
    // 84 fixed bytes, the list's count and one transfer of 48.
    expect(signed.bodyBytes).toBe(136);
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
      declaration: null,
      owner: {
        scheme: "SLH-BLAKE2s-128s",
        publicKey: key.publicKey,
        keyHash: expect.stringMatching(/^0x[0-9a-f]{64}$/),
        signatureBytes: 7856,
      },
      custody: null,
      signaturesVerify: true,
      bodyBytes: 136,
      transactionBytes: signed.transactionBytes,
    };
    expect(view).toEqual(expected);
    key.free();
  });

  it("signs an account's first payment with its declaration, which hashes to the sender", () => {
    const key = signer.WalletKey.funded(1n, 450, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
    const request = {
      network: 1,
      nonce: 0,
      price: "2",
      priority: "1",
      transfers: [{ recipient: "0x" + "5a".repeat(32), amount: "250000" }],
    };
    const signed = JSON.parse(signPayment(key, request));
    // The declaration of a single-key account is 91 bytes: a definition of 59 and the salt.
    expect(signed.bodyBytes).toBe(136 + 91);
    const view = JSON.parse(signer.decodeTransaction(signed.raw));
    expect(view).toMatchObject({ sender: FUNDED_450, nonce: 0, signaturesVerify: true, bodyBytes: 227 });
    const declaration: DeclarationView = {
      address: FUNDED_450,
      definition: {
        keyHashes: [view.owner.keyHash],
        threshold: 1,
        transferDelaySeconds: 0,
        ownerDelaySeconds: 0,
        recoveryDelaySeconds: null,
        watchtowers: [],
        guardian: null,
      },
      salt: expect.stringMatching(/^0x[0-9a-f]{64}$/),
      declarationBytes: 91,
    };
    expect(view.declaration).toEqual(declaration);
    key.free();
  });

  it("signs for the network the request names", () => {
    const key = signer.WalletKey.funded(1n, 450, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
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
    const key = signer.WalletKey.funded(1n, 450, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
    const first = "0x" + "5a".repeat(32);
    const second = "0x" + "6b".repeat(32);
    const transfers = [
      { recipient: first, amount: "1000" },
      { recipient: second, amount: "20" },
      { recipient: first, amount: "3" },
    ];
    const request = { network: 1, nonce: 4, price: "2", priority: "1", transfers };
    const signed = JSON.parse(signPayment(key, request));
    // 136 bytes for one transfer, and 48 for each more: a 32-byte recipient and a 16-byte amount.
    expect(signed.bodyBytes).toBe(232);
    const view = JSON.parse(signer.decodeTransaction(signed.raw));
    expect(view).toMatchObject({ hash: signed.hash, sender: key.address, nonce: 4, transfers, signaturesVerify: true });
    // The gas of one transfer (53,176) with two more balance changes (500 each), 96 more body
    // bytes (16 each) and one new account (20,000), counted once though it is paid twice.
    const preview = JSON.parse(previewPayment(key, request, [first], "1", "1000000"));
    expect(preview.gas).toBe(53_176 + 2 * 500 + 96 * 16 + 20_000);
    expect(preview.totalAmount).toBe("1023");
    key.free();
  });

  it("prices a payment with the node's gas, and an account's first one with its declaration", () => {
    const key = signer.WalletKey.funded(1n, 450, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
    const recipient = "0x" + "22".repeat(32);
    const request = { network: 1, nonce: 5, price: "2", priority: "1", transfers: [{ recipient, amount: "1000" }] };
    // 50,000 for the signature, 136 x 16 for the body and 2 x 500 for the balance changes.
    expect(JSON.parse(previewPayment(key, request, [], "1", "1000000"))).toEqual({
      // Account 450 declares no transfer delay.
      waits: false,
      bodyBytes: 136,
      declarationGas: null,
      gas: 53_176,
      leastGas: 53_176,
      // ledger_core's bound at this account's one signature, in any state: a new record for the
      // recipient, and the row of a transfer that waits, which this account, with no delay and
      // no watchtowers, never does.
      maxGas: 53_176 + 20_000 + 20_000,
      totalAmount: "1000",
      maxFee: "106352",
      feeAtBasePrice: "106352",
      burnedAtBasePrice: "53176",
      tipAtBasePrice: "53176",
      balanceAfter: "892648",
    });
    // And 20,000 for the recipient's new record.
    const creating = JSON.parse(previewPayment(key, request, [recipient], "1", "1000000"));
    expect(creating.gas).toBe(73_176);
    expect(creating.maxFee).toBe("146352");
    expect(creating.balanceAfter).toBe("852648");
    // At nonce 0 the 91 bytes of the declaration (16 each) and the 59 of its definition, written
    // to the state (64 each).
    const first = JSON.parse(previewPayment(key, { ...request, nonce: 0 }, [], "1", "1000000"));
    expect(first).toMatchObject({ bodyBytes: 227, declarationGas: 5_232, gas: 58_408, leastGas: 58_408, maxGas: 98_408 });
    key.free();
  });

  it("co-signs a transfer of a funded account of odd index with its guardian, account 0", () => {
    const even = signer.WalletKey.funded(1n, 450, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
    const odd = signer.WalletKey.funded(1n, 451, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
    const account0 = signer.WalletKey.funded(1n, 0, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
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
    const owner = signer.WalletKey.funded(1n, 451, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
    const account0 = signer.WalletKey.funded(1n, 0, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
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
    const odd = signer.WalletKey.funded(1n, 451, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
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
    // A payment of one transfer (53,176) and a second signature (50,000).
    expect(paysNow).toBe(103_176);
    const waits = gas({ guardianDefinition, waits: true, basePrice: "1", balance: "1000000" });
    // Its row of the queue, and the record the row pays for its one new recipient.
    expect(waits).toBe(paysNow + 20_000);
    // Unsaid, it waits: account 451 declares a transfer delay, as every odd one does.
    expect(gas({ guardianDefinition, basePrice: "1", balance: "1000000" })).toBe(waits);
    expect(() => gas({ basePrice: "1", balance: "1000000" })).toThrow("the guardian's definition is needed to count its signatures");
    odd.free();
  });

  it("derives an account of odd index from the network's transfer delays", () => {
    // Funded account 1 of a devnet of the standard delays (3 minutes to 2 days) at 60-second
    // blocks: the address the devnet's chain_params_test pins too.
    const standard = signer.WalletKey.funded(1n, 1, "SLH-BLAKE2s-128s", 60n, 180n, 172_800n);
    expect(standard.address).toBe("0x0067c4a9db9d2609c166f8c5b94d3f805dc23f196f841cb27cb46ab6ca3b1400");
    const short = signer.WalletKey.funded(1n, 1, "SLH-BLAKE2s-128s", 60n, 2n, 172_800n);
    expect(short.address).not.toBe(standard.address);
    expect(() => signer.WalletKey.funded(1n, 1, "SLH-BLAKE2s-128s", 60n, 172_801n, 172_800n)).toThrow(
      "a shortest transfer delay of 172801 s is above the longest, 172800 s",
    );
    expect(() => signer.WalletKey.funded(1n, 1, "SLH-BLAKE2s-128s", 60n, 180n, 31_536_001n)).toThrow(
      "a longest transfer delay of 31536001 s is above 31536000 s, the longest any network allows",
    );
    for (const key of [standard, short]) key.free();
  });

  it("refuses a malformed request with the reason", () => {
    const key = signer.WalletKey.funded(1n, 450, "SLH-BLAKE2s-128s", 10n, 2n, 172_800n);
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
    expect(() => signer.WalletKey.funded(1n, 450, "RSA-2048", 10n, 2n, 172_800n)).toThrow("no signature scheme is named RSA-2048");
    key.free();
  });

  it("gives the block gas limit of ledger_core", () => {
    expect(signer.blockGasLimit()).toBe(30_000_000n);
  });

  it("makes the account of a seed the browser drew, as the native build does", () => {
    // The same seed and address as the signer's Rust test wallet_account_test, so both builds agree.
    const key = signer.WalletKey.fromSeed("SLH-BLAKE2s-128s", "0x" + "09".repeat(48));
    expect(key.address).toBe("0x48766a06226b09974ca1ac74c9625ec5c492c47d5d75bca05645c40d2ecd56f4");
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
