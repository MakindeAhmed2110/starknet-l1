// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActiveAccount, ReplacementKey } from "@/lib/accounts";
import { type DelayParams, NodeApi, parseAccount } from "@/lib/nodeApi";
import type { SentTransaction } from "@/lib/sentLog";
import type { ActionPreview, KeyInfo, SignedAction } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

import { RecoverSheet } from "./RecoverSheet";

afterEach(cleanup);

const scheme = "SLH-BLAKE2s-128s";
const ME = "0x" + "aa".repeat(32);
const GUARDIAN = "0x" + "00".repeat(32);
const NEW_PUBLIC_KEY = "0x" + "bb".repeat(32);
const guardianKey = { kind: "seed" as const, scheme, seed: "0x" + "01".repeat(48) };
const guarded: ActiveAccount = {
  label: "Account 5",
  badge: "5",
  address: ME,
  keySlot: { schemeType: 2, publicKey: ME },
  key: { kind: "funded", network: 1, schemes: [scheme], index: 5 },
  guardian: { address: GUARDIAN, label: "Account 0", key: guardianKey },
};
const OTHER_SCHEME = "SLH-BLAKE2s-128f";
const PARAMS: DelayParams = { maxPolicyChangeTip: "10", maxAlertTip: "10" };
const newKey: KeyInfo = {
  address: "0x" + "cc".repeat(32),
  publicKey: NEW_PUBLIC_KEY,
  scheme,
  guardian: null,
  setup: null,
  keySlot: { schemeType: 2, publicKey: NEW_PUBLIC_KEY },
  loadMs: 0,
};

/** The guarded account's policy as the node writes it: a ten-minute owner rule, and a guardian-only one when `recovery`. */
function accountJson(recovery: boolean) {
  const owner = { guardian_required: false, owner_threshold: 1, delay: "ten_minutes" };
  return {
    head: { hash: "0x" + "22".repeat(32), height: "119" },
    exists: true,
    balance: "1000000000",
    nonce: "4",
    policy_state: {
      in_force: {
        keys: [[{ scheme: "slh_blake2s_128s", public_key: ME }, null]],
        transfer_triplets: [{ guardian_required: true, owner_threshold: 1, delay: "ten_minutes" }],
        change_policy_triplets: recovery ? [owner, { guardian_required: true, owner_threshold: 0, delay: "ten_minutes" }] : [owner],
        threshold_as_guardian: 1, threshold_as_watcher: null, watchers: [],
        guardian: GUARDIAN,
      },
      pending_change: null,
    },
  };
}

const preview: ActionPreview = {
  waits: false, bodyBytes: 100, gas: 60_000, leastGas: 60_000, maxGas: 80_000, totalAmount: "0",
  maxFee: "120000", feeAtBasePrice: "120000", burnedAtBasePrice: "60000", tipAtBasePrice: "60000",
  balanceAfter: "999880000",
};
const signed: SignedAction = { hash: "0x" + "cd".repeat(32), raw: "0x0a0b0c", bodyBytes: 100, transactionBytes: 8_000, signingMs: 260 };

/** What `onKeepReplacementKey` had been called with when the recovery was submitted. */
let keptAtSubmit: unknown[] | undefined;
let onKeep: ReturnType<typeof vi.fn> | undefined;

function node(account: unknown, error?: { code: number; message: string }, edgeRefusesSubmit = false): typeof fetch {
  return (async (_url: string | URL | Request, init?: RequestInit) => {
    const calls = JSON.parse(String(init?.body)) as { id: number; method: string }[];
    // The network's edge refuses the submission before any node sees it.
    if (edgeRefusesSubmit && calls.some((call) => call.method === "spq_submitTransaction")) {
      return new Response("Forbidden", { status: 403 });
    }
    const answers = calls.map((call) => {
      if (call.method === "spq_getHead") {
        return { jsonrpc: "2.0", id: call.id, result: { hash: ME, height: "119", timestamp: "1050", next_base_price: "1" } };
      }
      if (call.method === "spq_submitTransaction") {
        keptAtSubmit = onKeep?.mock.calls.map((each) => each[0]);
        return error === undefined
          ? { jsonrpc: "2.0", id: call.id, result: { hash: signed.hash, status: "pool" } }
          : { jsonrpc: "2.0", id: call.id, error };
      }
      return { jsonrpc: "2.0", id: call.id, result: account };
    });
    return new Response(JSON.stringify(answers), { status: 200 });
  }) as typeof fetch;
}

function renderSheet(
  recovery: boolean,
  options: {
    checksOff?: boolean; error?: { code: number; message: string }; edgeRefusesSubmit?: boolean; schemes?: string[]; secondRule?: boolean;
  } = {},
) {
  const nodeAccount = accountJson(recovery);
  if (options.secondRule) nodeAccount.policy_state.in_force.change_policy_triplets.push({
    guardian_required: true, owner_threshold: 0, delay: "thirty_minutes",
  });
  const previewAction = vi.fn<SignerClient["previewAction"]>(async () => preview);
  const signAction = vi.fn<SignerClient["signAction"]>(async () => signed);
  const seedLength = vi.fn<SignerClient["seedLength"]>(async () => 48);
  const loadKey = vi.fn<SignerClient["loadKey"]>(async () => newKey);
  const signer = {
    seedLength,
    loadKey,
    previewAction,
    signAction,
  } as unknown as SignerClient;
  const onSent = vi.fn<(sent: SentTransaction) => void>();
  const onKeepReplacementKey = vi.fn<(key: ReplacementKey) => void>();
  const onDropReplacementKey = vi.fn<(key: ReplacementKey) => void>();
  onKeep = onKeepReplacementKey;
  keptAtSubmit = undefined;
  const sheet = (me: ActiveAccount) => (
    <RecoverSheet
      api={new NodeApi("https://node.test/v0", node(nodeAccount, options.error, options.edgeRefusesSubmit))}
      signer={signer}
      networkId={1}
      scheme={scheme}
      schemes={options.schemes ?? [scheme, OTHER_SCHEME]}
      delayParams={PARAMS}
      me={me}
      myAccount={parseAccount(ME, nodeAccount)}
      nextBasePrice="1"
      checksOff={options.checksOff ?? false}
      onClose={() => {}}
      onSent={onSent}
      onKeepReplacementKey={onKeepReplacementKey}
      onDropReplacementKey={onDropReplacementKey}
    />
  );
  const { rerender } = render(sheet(guarded));
  return {
    previewAction, signAction, onSent, onKeepReplacementKey, onDropReplacementKey, seedLength, loadKey,
    rerender: (me: ActiveAccount) => rerender(sheet(me)),
  };
}

describe("RecoverSheet", () => {
  it("lets the guardian use a later recovery rule and previews its wait", async () => {
    const { previewAction } = renderSheet(true, { secondRule: true });
    fireEvent.change(screen.getByLabelText("Recovery rule"), { target: { value: "2" } });
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText(/waits 30 min from the block that includes it/);
    expect(previewAction.mock.calls[0]?.[1].action).toMatchObject({ tripletIndex: 2 });
  });

  it("has the guardian alone sign the recovery rule's change to a new key, and keeps the key for the account", async () => {
    const { previewAction, signAction, onSent, onKeepReplacementKey, onDropReplacementKey } = renderSheet(true);
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText(/waits 10 min from the block that includes it/);
    const request = previewAction.mock.calls[0]![1];
    expect(previewAction.mock.calls[0]![0]).toEqual(guardianKey);
    expect(request).toEqual({
      network: 1,
      nonce: 4,
      price: "2",
      priority: "1",
      signingMode: "guardian",
      sender: ME,
      action: {
        kind: "changePolicy",
        tripletIndex: 1,
        proposedPolicy: {
          keys: [{ slots: [{ schemeType: 2, publicKey: NEW_PUBLIC_KEY }] }],
          transferTriplets: [{ guardianRequired: true, ownerThreshold: 1, delay: 1 }],
          changePolicyTriplets: [
            { guardianRequired: false, ownerThreshold: 1, delay: 1 },
            { guardianRequired: true, ownerThreshold: 0, delay: 1 },
          ],
          guardian: GUARDIAN,
          watchers: [],
          thresholdAsGuardian: 1,
          thresholdAsWatcher: null,
        },
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "Sign as the guardian" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(signAction).toHaveBeenCalledWith(guardianKey, request);
    expect(onKeepReplacementKey).toHaveBeenCalledTimes(1);
    const kept = onKeepReplacementKey.mock.calls[0]![0];
    // Kept before the node was asked: a tab closed while it answers keeps the key.
    expect(keptAtSubmit).toEqual([kept]);
    expect(onDropReplacementKey).not.toHaveBeenCalled();
    expect({ address: kept.address, scheme: kept.scheme }).toEqual({ address: ME, scheme });
    expect(kept.seed).toMatch(/^0x[0-9a-f]{96}$/);
    expect(onSent.mock.calls[0]![0]).toMatchObject({ kind: "change", from: ME, nonce: 4, hash: signed.hash });
  });

  it("shows no scheme picker on a network of one scheme", () => {
    renderSheet(true, { schemes: [scheme] });
    expect(screen.queryByLabelText("Scheme of the new key")).toBeNull();
  });

  it("makes the new key of another scheme the network accepts, when picked", async () => {
    const { seedLength, loadKey, onSent, onKeepReplacementKey } = renderSheet(true);
    const picker = screen.getByLabelText("Scheme of the new key") as HTMLSelectElement;
    expect(picker.value).toBe(scheme);
    fireEvent.change(picker, { target: { value: OTHER_SCHEME } });
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    expect(await screen.findByText("Keys · one new SLH-BLAKE2s-128f key, made in this browser")).toBeTruthy();
    expect(seedLength).toHaveBeenCalledWith(OTHER_SCHEME);
    expect(loadKey.mock.calls[0]![0]).toMatchObject({ kind: "seed", scheme: OTHER_SCHEME });
    fireEvent.click(screen.getByRole("button", { name: "Sign as the guardian" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(onKeepReplacementKey.mock.calls[0]![0]).toMatchObject({ address: ME, scheme: OTHER_SCHEME });
    expect(onSent.mock.calls[0]![0].change).toContain("Keys · one new SLH-BLAKE2s-128f key, made in this browser");
  });

  it("turns Confirm off, and says why, when the wallet loses the guardian's key after Review", async () => {
    const { signAction, rerender } = renderSheet(true);
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    const confirm = await screen.findByRole("button", { name: "Sign as the guardian" });
    expect(confirm).toHaveProperty("disabled", false);
    // The guardian in force is now another account, whose key the wallet cannot derive.
    rerender({ ...guarded, guardian: { address: "0x" + "0f".repeat(32), label: "0x0f0f…", key: undefined } });
    expect(screen.getByText(/The guardian in force changed: this wallet cannot sign as it/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Sign as the guardian" })).toHaveProperty("disabled", true);
    expect(signAction).not.toHaveBeenCalled();
  });

  it("drops the kept key when the network refuses the submission before any node sees it", async () => {
    const { onSent, onKeepReplacementKey, onDropReplacementKey } = renderSheet(true, { edgeRefusesSubmit: true });
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    fireEvent.click(await screen.findByRole("button", { name: "Sign as the guardian" }));
    await waitFor(() => expect(onDropReplacementKey).toHaveBeenCalledTimes(1));
    expect(onDropReplacementKey).toHaveBeenCalledWith(onKeepReplacementKey.mock.calls[0]![0]);
    expect(onSent).not.toHaveBeenCalled();
  });

  it("stops a recovery of an account with no recovery rule", async () => {
    const { previewAction } = renderSheet(false);
    expect(screen.getByText(/No change rule of this account lets the guardian sign alone/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    expect(await screen.findByText("No change rule of this account lets the guardian sign alone: Policy adds one.")).toBeTruthy();
    expect(previewAction).not.toHaveBeenCalled();
  });

  it("with the checks off, signs for the owner rule, expects SIGNATURE_COUNT_MISMATCH, and keeps no key the node refused", async () => {
    const { previewAction, onSent, onKeepReplacementKey, onDropReplacementKey } = renderSheet(false, {
      checksOff: true,
      error: { code: 5, message: "SIGNATURE_COUNT_MISMATCH" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    // Once as the warning, once as what the node is expected to answer.
    expect(await screen.findAllByText("No change rule of this account lets the guardian sign alone: Policy adds one.")).toHaveLength(2);
    expect(previewAction.mock.calls[0]![1].action).toMatchObject({ kind: "changePolicy", tripletIndex: 0 });
    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(onSent.mock.calls[0]![0].answer).toMatchObject({ kind: "refused", code: "SIGNATURE_COUNT_MISMATCH" });
    // The node answered as the wallet predicted.
    expect(screen.getByText("As expected")).toBeTruthy();
    // Kept while the node answered, then dropped on its refusal.
    expect(onDropReplacementKey).toHaveBeenCalledWith(onKeepReplacementKey.mock.calls[0]![0]);
  });
});
