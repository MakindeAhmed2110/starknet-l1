import { describe, expect, it, vi } from "vitest";
import type { ActiveAccount, KeyRef } from "./accounts";
import { guardianWallet, prepareSigning, reviewRequest } from "./guardian";
import { type AccountState, type NetworkInfo, type NodeApi, initialPolicy, withOwnerKey } from "./nodeApi";
import { paymentAction, type TransactionView } from "./signer/protocol";
import type { SignerClient } from "./signer/signerClient";

const hex = (byte: string) => "0x" + byte.repeat(32);
const scheme = "SLH-BLAKE2s-128s";
const network: NetworkInfo = {
  networkId: 1,
  genesisHash: hex("44"),
  schemes: [scheme],
  apiVersion: "1",
  txVersions: [1],
  blockIntervalSeconds: 10,
  maxFutureTimestampSeconds: 60,
  fundedAccounts: 512,
  delayParams: { maxPolicyChangeTip: "10", maxAlertTip: "10" },
  nodeCommit: undefined,
};
const address = hex("ab");
const key: KeyRef = { kind: "seed", scheme, seed: hex("aa") };
const guardian = { label: "Guardian", address, key: undefined };
const me: ActiveAccount = {
  address: hex("11"),
  key,
  keySlot: { schemeType: 2, publicKey: hex("22") },
  label: "Sender",
  badge: "S",
  guardian,
};
const request = paymentAction(
  {
    network: 1,
    nonce: 1,
    price: "2",
    priority: "1",
    transfers: [{ recipient: hex("33"), amount: "5" }],
  },
  "both",
);
const hash = hex("77");
const sig = { keyHash: address, publicKey: hex("55"), scheme, signatureBytes: 7856 };

function account(address: string): AccountState {
  return {
    address,
    nonce: 1,
    balance: "1000000",
    exists: true,
    headHash: hex("cc"),
    headHeight: 10,
    policyState: { inForce: initialPolicy(), pendingChange: undefined },
  };
}

function fixture() {
  const sender = account(me.address);
  const role = account(address);
  sender.policyState.inForce = {
    ...withOwnerKey(initialPolicy(), me.keySlot),
    guardian: address,
    transferTriplets: [{ guardianRequired: true, ownerThreshold: 1, delay: 0 }],
  };
  const api = {
    account: async (a: string) => (a === me.address ? sender : role),
    accounts: async (addresses: string[]) => new Map(addresses.map((a) => [a, account(a)])),
  } as NodeApi;
  const tx = {
    ...request,
    version: 1,
    hash,
    sender: me.address,
    action: "transfer",
    tripletIndex: 0,
    metadata: null,
    transfers: [{ recipient: hex("33"), amount: "5" }],
    senderSigners: [],
    guardianSigners: [sig],
    signaturesVerify: true,
  } as unknown as TransactionView;
  const signApproved = vi.fn();
  const signAction = vi.fn();
  const decodeTransaction = vi.fn(async () => tx);
  const signer = {
    unsignedAction: async () => ({ hash, raw: "0x01" }),
    decodeTransaction,
    signApproved,
    signAction,
    loadKey: async () => ({ address, scheme, publicKey: sig.publicKey }),
    previewAction: async () => ({ maxFee: "206000" }),
  } as unknown as SignerClient;
  const guardians = guardianWallet(api, signer, network, 512, new Map(), [], []);
  const plan = () => prepareSigning({ me, signer, guardians }, sender, request);
  return { sender, role, signer, guardians, plan, tx, signApproved, signAction, decodeTransaction };
}

function file(genesis = network.genesisHash) {
  return new File([JSON.stringify({ network: 1, genesis, raw: "0x02" })], "reply.json");
}

describe("guardian approval", () => {
  it("checks the exact reply, then checks again before signing", async () => {
    const { plan, signApproved, sender } = fixture();
    const review = await plan();
    const approval = await review.external!.verify(file());
    expect(signApproved).not.toHaveBeenCalled();
    sender.nonce++;
    await expect(review.sign(approval)).rejects.toThrow("nonce or policy changed");
    expect(signApproved).not.toHaveBeenCalled();
  });

  it("checks bounds and genesis before decoding", async () => {
    const { plan, decodeTransaction } = fixture();
    const review = await plan();
    await expect(review.external!.verify(file(hex("ee")))).rejects.toThrow("different network");
    const limit = 256 * 1024;
    const text = await file().text();
    await expect(review.external!.verify(new File([text.padEnd(limit + 1)], "big"))).rejects.toThrow("too large");
    expect(decodeTransaction).not.toHaveBeenCalled();
    await expect(review.external!.verify(new File([text.padEnd(limit)], "limit"))).resolves.toBe("0x02");
  });

  it("rejects truncated JSON and non-canonical transaction hex before decoding either file", async () => {
    const { plan, guardians, decodeTransaction } = fixture();
    const review = await plan();
    const malformed = [
      '{"network":1,"raw":"0x02"',
      ...["0x", "0x001", "0x0A", "0x0x00", "00", "0xgg", "0x00 ", null, 1].map((raw) =>
        JSON.stringify({ network: network.networkId, genesis: network.genesisHash, raw }),
      ),
    ];
    for (const text of malformed) {
      const broken = new File([text], "malformed.json");
      await expect(review.external!.verify(broken)).rejects.toThrow(/guardian file/);
      await expect(reviewRequest(guardians, broken, me)).rejects.toThrow(/guardian file/);
    }
    expect(decodeTransaction).not.toHaveBeenCalled();
  });

  it("rejects edits, extra signatures, wrong keys and disabled or multi-key guardian roles", async () => {
    const { plan, tx, role, signApproved } = fixture();
    const review = await plan();
    for (const fields of [
      { hash: hex("99") },
      { signaturesVerify: false },
      { senderSigners: [sig] },
      { guardianSigners: [] },
      { guardianSigners: [sig, sig] },
      { guardianSigners: [{ ...sig, keyHash: hex("33") }] },
    ]) {
      const before = { ...tx };
      Object.assign(tx, fields);
      await expect(review.external!.verify(file())).rejects.toThrow();
      Object.assign(tx, before);
    }
    role.policyState.inForce.thresholdAsGuardian = null;
    await expect(review.external!.verify(file())).rejects.toThrow("disabled");
    role.policyState.inForce.thresholdAsGuardian = 2;
    await expect(review.external!.verify(file())).rejects.toThrow("multiple");
    expect(signApproved).not.toHaveBeenCalled();
  });

  it("uses the active replacement slot instead of the original key hash", async () => {
    const { plan, role, signApproved, tx } = fixture();
    const review = await plan();
    const replacement = hex("88");
    role.policyState.inForce = withOwnerKey(initialPolicy(), { schemeType: 2, publicKey: replacement });
    await expect(review.external!.verify(file())).rejects.toThrow("current guardian");
    tx.guardianSigners = [{ ...sig, publicKey: replacement, keyHash: hex("66") }];
    await review.sign(await review.external!.verify(file()));
    expect(signApproved).toHaveBeenCalledWith(key, request, "0x02");
  });

  it("only accepts the first enabled slot of a logical key", async () => {
    const { guardians, sender, signer, role } = fixture();
    const first = "SLH-DSA-SHA2-128s";
    const wallet = { ...guardians, network: { ...network, schemes: [first, scheme] as [string, string] } };
    const review = await prepareSigning({ me, signer, guardians: wallet }, sender, request);
    const slots = [{ schemeType: 1, publicKey: hex("66") }, { schemeType: 2, publicKey: sig.publicKey }];
    role.policyState.inForce = { ...initialPolicy(), keys: [{ slots }] };
    await expect(review.external!.verify(file())).rejects.toThrow("current guardian");
    const enabledSecond = await prepareSigning({ me, signer, guardians }, sender, request);
    await expect(enabledSecond.external!.verify(file())).resolves.toBe("0x02");
  });

  it("uses one local confirmation and stops if the guardian key changes", async () => {
    const { guardians, signer, sender, role, signAction } = fixture();
    const wallet = { ...guardians, resolve: () => guardians.resolve(address, 506) };
    const review = await prepareSigning({ me, signer, guardians: wallet }, sender, request);
    expect(review.external).toBeUndefined();
    await review.sign();
    expect(signAction).toHaveBeenCalledWith(key, request, expect.objectContaining({ index: 506 }));
    role.policyState.inForce = withOwnerKey(initialPolicy(), { schemeType: 2, publicKey: hex("88") });
    await expect(review.sign()).rejects.toThrow("guardian key changed");
    expect(signAction).toHaveBeenCalledTimes(1);
  });

  it("only lets the current guardian approve an unsigned request under a matching rule", async () => {
    const { guardians, tx, sender, signAction } = fixture();
    const selected = { ...me, address };
    const wallet = { ...guardians, resolve: () => guardians.resolve(address, 506) };
    await expect(reviewRequest(wallet, file(), selected)).rejects.toThrow("unsigned");
    tx.guardianSigners = [];
    await expect(reviewRequest(wallet, file(), me)).rejects.toThrow("active guardian");
    const review = await reviewRequest(wallet, file(), selected);
    expect(review.fee).toBe("206000");
    sender.policyState.inForce = { ...sender.policyState.inForce, transferTriplets: initialPolicy().transferTriplets };
    await expect(review.approve()).rejects.toThrow("policy changed");
    await expect(reviewRequest(wallet, file(), selected)).rejects.toThrow("does not support");
    expect(signAction).not.toHaveBeenCalled();
  });
});
