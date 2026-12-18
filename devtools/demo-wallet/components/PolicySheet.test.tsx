// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActiveAccount, ReplacementKey } from "@/lib/accounts";
import { type AccountState, DELAY_NAMES, type DelayParams, NodeApi, parseAccount } from "@/lib/nodeApi";
import type { SentTransaction } from "@/lib/sentLog";
import type { ActionPreview, SignedAction } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

import { PolicySheet, PendingNote } from "./PolicySheet";

afterEach(cleanup);

const scheme = "SLH-BLAKE2s-128s";
const OTHER_SCHEME = "SLH-BLAKE2s-128f";
const ME = "0x" + "aa".repeat(32);
const GUARDIAN = "0x" + "00".repeat(32);
const TOWER = "0x" + "0b".repeat(32);
const guardianKey = { kind: "seed" as const, scheme, seed: "0x" + "01".repeat(48) };
const alone: ActiveAccount = {
  label: "My account 1",
  badge: "M1",
  address: ME,
  keySlot: { schemeType: 2, publicKey: ME },
  key: { kind: "seed", scheme, seed: "0x" + "09".repeat(48) },
};
const guarded: ActiveAccount = { ...alone, guardian: { address: GUARDIAN, label: "Account 0", key: guardianKey } };

const PARAMS: DelayParams = {
  maxPolicyChangeTip: "10",
  maxAlertTip: "10",
};

/** A key as the node writes it. */
type NodeKey = { scheme: string; public_key: string };

/** A policy as the node writes it, with rules of the delay of tag `delay`. */
function policyJson(guardian: string | null, delay: number) {
  return {
    keys: [[{ scheme: "slh_blake2s_128s", public_key: ME }, null] as [NodeKey, NodeKey | null]],
    transfer_triplets: [{ guardian_required: guardian !== null, owner_threshold: 1, delay: DELAY_NAMES[delay] }],
    change_policy_triplets: [{ guardian_required: guardian !== null, owner_threshold: 1, delay: DELAY_NAMES[delay] }],
    threshold_as_guardian: 1, threshold_as_watcher: null, watchers: [] as string[],
    guardian,
  };
}

/** An account as the node writes it, at timestamp 1,050, with `pending` the change it requested last. */
function accountJson(guardian: string | null, delay: number, pending: unknown = null) {
  return {
    head: { hash: "0x" + "22".repeat(32), height: "119" },
    exists: true,
    balance: "1000000000",
    nonce: "4",
    policy_state: {
      in_force: policyJson(guardian, delay),
      pending_change: pending,
    },
  };
}

const preview: ActionPreview = {
  waits: false,
  bodyBytes: 100,
  gas: 60_000,
  leastGas: 60_000,
  maxGas: 80_000,
  totalAmount: "0",
  maxFee: "120000",
  feeAtBasePrice: "120000",
  burnedAtBasePrice: "60000",
  tipAtBasePrice: "60000",
  balanceAfter: "999880000",
};
const signed: SignedAction = { hash: "0x" + "cd".repeat(32), raw: "0x0a0b0c", bodyBytes: 100, transactionBytes: 8_000, signingMs: 260 };

/** A node where `me` and account 0 are `account`; its submit answers with `error` when given one. */
function node(account: unknown, error?: { code: number; message: string; data?: unknown }): typeof fetch {
  return (async (_url: string | URL | Request, init?: RequestInit) => {
    const calls = JSON.parse(String(init?.body)) as { id: number; method: string; params?: { address?: string } }[];
    const answers = calls.map((call) => {
      if (call.method === "spq_getHead") {
        return { jsonrpc: "2.0", id: call.id, result: { hash: ME, height: "119", timestamp: "1050", next_base_price: "1" } };
      }
      if (call.method === "spq_getTransactionStatus") {
        return { jsonrpc: "2.0", id: call.id, result: { head: { hash: "0x" + "22".repeat(32), height: "119" }, inclusion: null } };
      }
      if (call.method === "spq_submitTransaction") {
        return error === undefined
          ? { jsonrpc: "2.0", id: call.id, result: { hash: signed.hash, status: "pool" } }
          : { jsonrpc: "2.0", id: call.id, error };
      }
      return {
        jsonrpc: "2.0",
        id: call.id,
        result: call.params?.address === GUARDIAN ? accountJson(null, 0) : account,
      };
    });
    return new Response(JSON.stringify(answers), { status: 200 });
  }) as typeof fetch;
}

function sheetProps(
  signer: Partial<SignerClient>,
  account: ActiveAccount,
  nodeAccount: ReturnType<typeof accountJson>,
  options: { checksOff?: boolean; error?: { code: number; message: string; data?: unknown } } = {},
) {
  const onSent = vi.fn<(sent: SentTransaction) => void>();
  const myAccount: AccountState = parseAccount(ME, nodeAccount);
  return {
    api: new NodeApi("https://node.test/v0", node(nodeAccount, options.error)),
    signer: signer as SignerClient,
    networkId: 1,
    scheme,
    schemes: [scheme, OTHER_SCHEME],
    timestamp: 1_050,
    watcherChoices: [TOWER],
    numFundedAccounts: 512,
    delayParams: PARAMS,
    me: account,
    myAccount,
    nextBasePrice: "1",
    checksOff: options.checksOff ?? false,
    labelOf: (address: string) => (address === TOWER ? "Account 252" : address === GUARDIAN ? "Account 0" : address),
    onClose: () => {},
    onSent,
    onKeepReplacementKey: vi.fn<(key: ReplacementKey) => void>(),
    onDropReplacementKey: vi.fn<(key: ReplacementKey) => void>(),
  };
}

function renderSheet(...args: Parameters<typeof sheetProps>) {
  const props = sheetProps(...args);
  render(<PolicySheet {...props} />);
  return props.onSent;
}

const pending = {
  proposed_policy: policyJson(null, 1), requested_at: "1000", own_due_at: "1600",
  triplet_index: 0, expected_activation_at: "8200",
};

function signerMock() {
  return {
    previewAction: vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview),
    signAction: vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed),
  };
}

function click(name: string | RegExp) {
  fireEvent.click(screen.getByRole("button", { name }));
}

function cancelAndReview() {
  click("Cancel transfers");
  click("Review cancellation");
}

const NEW_PUBLIC_KEY = "0x" + "0b".repeat(32);

/** A signer that also makes keys: each seed gives the key `NEW_PUBLIC_KEY`. */
function rotatingSignerMock(newScheme = scheme) {
  return {
    ...signerMock(),
    seedLength: vi.fn<SignerClient["seedLength"]>().mockResolvedValue(48),
    loadKey: vi.fn<SignerClient["loadKey"]>().mockResolvedValue({
      address: "0x" + "ee".repeat(32), keySlot: { schemeType: newScheme === scheme ? 2 : 3, publicKey: NEW_PUBLIC_KEY }, publicKey: NEW_PUBLIC_KEY,
      scheme: newScheme, guardian: null, setup: null, loadMs: 0,
    }),
  };
}

describe("PendingNote", () => {
  it("shows the activation estimate including watcher extensions", () => {
    const account = parseAccount(ME, accountJson(null, 1, pending));
    render(<PendingNote pending={account.policyState?.pendingChange} labelOf={String} />);
    expect(screen.getByText(/Pending change/).textContent).toContain("02:16:40 UTC");
  });
});

describe("PolicySheet", () => {
  it("shows the actual rules, alert opt-in and what to send, in words", () => {
    renderSheet({}, alone, accountJson(null, 0));
    expect(screen.getByRole("button", { name: "Rules", pressed: true })).toBeDefined();
    expect(screen.getByRole("button", { name: "Cancel transfers", pressed: false })).toBeDefined();
    click("Security");
    expect(screen.getByLabelText("Send alerts")).toHaveProperty("checked", false);
    click("Current policy");
    expect(screen.getAllByText("1 owner · immediate")).toHaveLength(2);
  });

  it("adds a recovery rule for an account with a guardian, and offers none without one", async () => {
    const signer = signerMock();
    renderSheet(signer, guarded, accountJson(GUARDIAN, 1));
    click("Security");
    fireEvent.click(screen.getByLabelText("Guardian recovery"));
    fireEvent.click(screen.getByRole("button", { name: "Review changes" }));
    await screen.findByText("Policy rule 2");
    expect(screen.getByText("+ Guardian · 10 min")).toBeTruthy();
    expect(screen.queryByText("Policy rule 1")).toBeNull();
    expect(signer.previewAction.mock.calls[0]?.[1].action).toMatchObject({
      proposedPolicy: { changePolicyTriplets: [
        { guardianRequired: true, ownerThreshold: 1, delay: 1 },
        { guardianRequired: true, ownerThreshold: 0, delay: 1 },
      ] },
    });
    cleanup();
    renderSheet({}, alone, accountJson(null, 0));
    click("Security");
    expect(screen.getByLabelText("Guardian recovery")).toHaveProperty("disabled", true);
  });

  it("says a recovery rule added waits as the first policy rule, and one already there keeps its own delay", () => {
    renderSheet({}, guarded, accountJson(GUARDIAN, 1));
    click("Security");
    expect(screen.getByText(/Adds a policy rule with the first rule’s delay/)).toBeTruthy();
    cleanup();
    const withRecovery = accountJson(GUARDIAN, 1);
    withRecovery.policy_state.in_force.change_policy_triplets.push({ guardian_required: true, owner_threshold: 0, delay: "thirty_minutes" });
    renderSheet({}, guarded, withRecovery);
    click("Security");
    expect(screen.getByText(/Recovery delay is 30 min/)).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Guardian recovery"));
    expect(screen.getByText("This change removes the recovery rule.")).toBeTruthy();
    cleanup();
    const recoveryFirst = accountJson(GUARDIAN, 1);
    recoveryFirst.policy_state.in_force.change_policy_triplets.unshift({ guardian_required: true, owner_threshold: 0, delay: "thirty_minutes" });
    renderSheet({}, guarded, recoveryFirst);
    click("Security");
    expect(screen.getByText(/Recovery delay is 30 min/)).toBeTruthy();
  });

  it("rotates the account's key to one made at Review, kept before it is sent", async () => {
    const signer = rotatingSignerMock();
    const props = sheetProps(signer, alone, accountJson(null, 0));
    let keptAtSubmit = 0;
    props.api.submitSigned = vi.fn(async () => {
      keptAtSubmit = props.onKeepReplacementKey.mock.calls.length;
      return { kind: "accepted" as const, hash: signed.hash, where: "pool" as const };
    });
    render(<PolicySheet {...props} />);
    click("Security");
    fireEvent.click(screen.getByLabelText("Replace signing key"));
    fireEvent.click(screen.getByRole("button", { name: "Review changes" }));
    await screen.findByRole("button", { name: "Copy current public key" });
    expect(screen.getByText(ME)).toBeTruthy();
    expect(screen.getByText(NEW_PUBLIC_KEY)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy proposed public key" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Changes 1", pressed: true })).toBeTruthy();
    expect(screen.queryByText("Transfer rule 1")).toBeNull();
    const generated = signer.loadKey.mock.calls[0]![0];
    if (generated.kind !== "seed") throw new Error("Expected a generated key");
    expect(document.body.textContent).not.toContain(generated.seed);
    click("Full policy");
    expect(screen.queryByText(ME)).toBeNull();
    expect(screen.getByText(NEW_PUBLIC_KEY)).toBeTruthy();
    expect(screen.getByText("Transfer rule 1")).toBeTruthy();
    expect(document.body.textContent).not.toContain(generated.seed);
    expect(signer.loadKey).toHaveBeenCalledTimes(1);
    const request = signer.previewAction.mock.calls[0]![1];
    expect(request.action).toMatchObject({
      kind: "changePolicy", tripletIndex: 0,
      proposedPolicy: { keys: [{ slots: [{ schemeType: 2, publicKey: NEW_PUBLIC_KEY }] }] },
    });
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(props.onSent).toHaveBeenCalledTimes(1));
    const seed = signer.loadKey.mock.calls[0]![0];
    expect(seed).toMatchObject({ kind: "seed", scheme });
    expect(props.onKeepReplacementKey).toHaveBeenCalledWith(
      expect.objectContaining({ address: ME, scheme, seed: (seed as { seed: string }).seed }),
    );
    expect(keptAtSubmit).toBe(1);
    expect(props.onDropReplacementKey).not.toHaveBeenCalled();
    expect(props.onSent.mock.calls[0]![0].change).toContain("Keys · one new SLH-BLAKE2s-128s key, made in this browser");
  });

  it("shows no scheme picker for the new key on a network of one scheme", () => {
    const props = { ...sheetProps(rotatingSignerMock(), alone, accountJson(null, 0)), schemes: [scheme] };
    render(<PolicySheet {...props} />);
    click("Security");
    fireEvent.click(screen.getByLabelText("Replace signing key"));
    expect(screen.queryByLabelText("Scheme of the new key")).toBeNull();
  });

  it("rotates the account's key to one of another scheme the network accepts, when picked", async () => {
    const signer = rotatingSignerMock(OTHER_SCHEME);
    const props = sheetProps(signer, alone, accountJson(null, 0));
    render(<PolicySheet {...props} />);
    expect(screen.queryByLabelText("Scheme of the new key")).toBeNull();
    click("Security");
    fireEvent.click(screen.getByLabelText("Replace signing key"));
    const picker = screen.getByLabelText("Scheme of the new key") as HTMLSelectElement;
    expect(picker.value).toBe(scheme);
    expect([...picker.options].map((option) => option.value)).toEqual([scheme, OTHER_SCHEME]);
    fireEvent.change(picker, { target: { value: OTHER_SCHEME } });
    fireEvent.click(screen.getByRole("button", { name: "Review changes" }));
    await screen.findByRole("button", { name: "Copy proposed public key" });
    expect(screen.getByText(scheme)).toBeTruthy();
    expect(screen.getByText(OTHER_SCHEME)).toBeTruthy();
    expect(signer.seedLength).toHaveBeenCalledWith(OTHER_SCHEME);
    const seed = signer.loadKey.mock.calls[0]![0];
    expect(seed).toMatchObject({ kind: "seed", scheme: OTHER_SCHEME });
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(props.onSent).toHaveBeenCalledTimes(1));
    expect(props.onKeepReplacementKey).toHaveBeenCalledWith(
      expect.objectContaining({ address: ME, scheme: OTHER_SCHEME, seed: (seed as { seed: string }).seed }),
    );
  });

  it("marks the new key refused when the node refuses the rotation, and says the wallet will not use it", async () => {
    const signer = rotatingSignerMock();
    const props = sheetProps(signer, alone, accountJson(null, 0), { error: { code: 18, message: "INVALID_ACCOUNT_POLICY" } });
    render(<PolicySheet {...props} />);
    click("Security");
    fireEvent.click(screen.getByLabelText("Replace signing key"));
    fireEvent.click(screen.getByRole("button", { name: "Review changes" }));
    fireEvent.click(await screen.findByRole("button", { name: "Confirm" }));
    await screen.findByText(/The wallet will not sign with the new key/);
    expect(props.onDropReplacementKey).toHaveBeenCalledWith(props.onKeepReplacementKey.mock.calls[0]![0]);
  });

  it("names the account a recovery key signs for as the change's sender", async () => {
    const signer = signerMock();
    const onSent = renderSheet(signer, { ...alone, sender: ME }, accountJson(null, 0));
    cancelAndReview();
    fireEvent.click(await screen.findByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(signer.previewAction.mock.calls[0]?.[1]).toMatchObject({ sender: ME });
    expect(signer.signAction.mock.calls[0]?.[1]).toMatchObject({ sender: ME });
  });

  it("signs with the key the review was built for, though the account's key changes before Confirm", async () => {
    const signer = signerMock();
    const props = sheetProps(signer, alone, accountJson(null, 0));
    const { rerender } = render(<PolicySheet {...props} />);
    cancelAndReview();
    const confirm = await screen.findByRole("button", { name: "Confirm" });
    // A recovery comes into force: the account now signs with its recovery key, of another scheme,
    // naming itself the sender.
    const replacementKey = { kind: "seed" as const, scheme: OTHER_SCHEME, seed: "0x" + "0e".repeat(48) };
    rerender(<PolicySheet {...props} scheme={OTHER_SCHEME} me={{ ...alone, key: replacementKey, sender: ME }} />);
    fireEvent.click(confirm);
    await waitFor(() => expect(props.onSent).toHaveBeenCalledTimes(1));
    expect(signer.signAction.mock.calls[0]?.[0]).toEqual(alone.key);
    expect(signer.signAction.mock.calls[0]?.[1]).not.toHaveProperty("sender");
    expect(await screen.findByText(/^Signed in .* s with SLH-BLAKE2s-128s$/)).toBeTruthy();
  });

  it("submits a complete proposal with the selected delay, watcher and threshold", async () => {
    const signer = signerMock();
    const onSent = renderSheet(signer, alone, accountJson(null, 0));
    click(/Edit Transfers rule 1/);
    fireEvent.change(screen.getByLabelText("Delay"), { target: { value: "1" } });
    click("Save rule");
    click("Watchtowers");
    fireEvent.focus(screen.getByRole("combobox"));
    fireEvent.click(screen.getByRole("option", { name: /Account 252/ }));
    click("Security");
    fireEvent.click(screen.getByLabelText("Send alerts"));
    fireEvent.click(screen.getByRole("button", { name: "Review changes" }));
    await screen.findByRole("button", { name: "Changes 3", pressed: true });
    expect(screen.getByText("immediate")).toBeTruthy();
    expect(screen.getByText(/It can take effect in the inclusion block/).textContent).toContain(
      "It can take effect in the inclusion block. A watchtower alert can delay activation.",
    );
    const fee = screen.getByText("Maximum fee");
    expect(fee.closest("details")).toHaveProperty("open", false);
    fireEvent.click(fee);
    expect(fee.closest("details")).toHaveProperty("open", true);
    expect(screen.getByText("Balance after")).toBeTruthy();
    expect(screen.getByText("10 min")).toBeTruthy();
    expect(screen.getByText("+ Account 252")).toBeTruthy();
    expect(screen.getByText("Off")).toBeTruthy();
    expect(screen.queryByText("Policy rule 1")).toBeNull();
    expect(screen.queryByText(ME)).toBeNull();
    fireEvent.click(screen.getByText("Watchtowers"));
    expect(screen.getByText(TOWER)).toBeTruthy();
    click("Full policy");
    expect(screen.getByText("Policy rule 1")).toBeTruthy();
    expect(screen.getByText("1 owner · 10 min")).toBeTruthy();
    expect(screen.getByText(ME)).toBeTruthy();
    expect(screen.queryByText("Off")).toBeNull();
    const request = signer.previewAction.mock.calls[0]?.[1];
    expect(request).toMatchObject({
      nonce: 4, signingMode: "owner",
      action: { kind: "changePolicy", tripletIndex: 0, proposedPolicy: {
        keys: [{ slots: [alone.keySlot] }], watchers: [TOWER], thresholdAsWatcher: 1,
        transferTriplets: [{ delay: 1 }], changePolicyTriplets: [{ delay: 0 }],
      } },
    });
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(signer.signAction).toHaveBeenCalledWith(alone.key, request, undefined);
  });

  it("signs the same request when the base price moves after review", async () => {
    const signer = signerMock();
    const props = sheetProps(signer, alone, accountJson(null, 0));
    const { rerender } = render(<PolicySheet {...props} />);
    cancelAndReview();
    await screen.findByRole("button", { name: "Confirm" });
    rerender(<PolicySheet {...props} nextBasePrice="5" />);
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(props.onSent).toHaveBeenCalledTimes(1));
    expect(signer.signAction.mock.calls[0]?.[1]).toBe(signer.previewAction.mock.calls[0]?.[1]);
    expect(signer.signAction.mock.calls[0]?.[1]).toMatchObject({ price: "2" });
  });

  it("accepts a full address and a funded index outside suggestions, catching duplicate and incomplete input", async () => {
    const signer = rotatingSignerMock();
    renderSheet(signer, alone, accountJson(null, 0));
    click("Watchtowers");
    const input = screen.getByRole("combobox");
    const enter = (value: string) => {
      fireEvent.change(input, { target: { value } });
      fireEvent.keyDown(input, { key: "Enter" });
    };
    enter("0x12");
    expect(screen.getByText(/64 hex digits/)).toBeTruthy();
    enter("0x" + "AB".repeat(32));
    enter("0x" + "ab".repeat(32));
    expect(screen.getByText(/Already following/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Review changes" })).toHaveProperty("disabled", true);
    enter("#7");
    await screen.findByText("Account 7");
    expect(signer.loadKey).toHaveBeenCalledWith(expect.objectContaining({ index: 7 }));
    click("Review changes");
    await screen.findByRole("button", { name: "Confirm" });
    expect(signer.previewAction.mock.calls[0]?.[1].action).toMatchObject({
      proposedPolicy: { watchers: ["0x" + "ab".repeat(32), "0x" + "ee".repeat(32)] },
    });
  });

  it("edits both sets of rules, rejects duplicates and authorizes under a current rule", async () => {
    const signer = signerMock();
    const account = accountJson(null, 0);
    account.policy_state.in_force.change_policy_triplets.push({ owner_threshold: 1, guardian_required: false, delay: "thirty_minutes" });
    renderSheet(signer, alone, account);
    click("Add rule");
    fireEvent.change(screen.getByLabelText("Delay"), { target: { value: "0" } });
    expect(screen.getByText(/already exists/)).toBeDefined();
    fireEvent.change(screen.getByLabelText("Delay"), { target: { value: "3" } });
    click("Add rule");
    click(/Policy changes/);
    click(/Edit Policy changes rule 2/);
    fireEvent.change(screen.getByLabelText("Delay"), { target: { value: "11" } });
    click("Save rule");
    fireEvent.change(screen.getByLabelText("Authorize this change"), { target: { value: "1" } });
    click("Review changes");
    await screen.findByRole("button", { name: "Confirm" });
    expect(screen.getByRole("button", { name: "Changes 2" })).toBeTruthy();
    expect(screen.getByText("+ 1 owner · 2 h")).toBeTruthy();
    expect(screen.getByText("30 min")).toBeTruthy();
    expect(screen.getByText("56 days")).toBeTruthy();
    expect(screen.getByText(/It waits 30 min from the block that includes it/)).toBeTruthy();
    expect(screen.queryByText(/It can take effect in the inclusion block/)).toBeNull();
    expect(screen.queryByText("Policy rule 1")).toBeNull();
    expect(signer.previewAction.mock.calls[0]?.[1].action).toMatchObject({
      tripletIndex: 1,
      proposedPolicy: { transferTriplets: [{ delay: 0 }, { delay: 3 }], changePolicyTriplets: [{ delay: 0 }, { delay: 11 }] },
    });
  });

  it("ignores Enter on a blank watcher query and still allows picking a suggestion", () => {
    renderSheet({}, alone, accountJson(null, 0));
    click("Watchtowers");
    const input = screen.getByRole("combobox");
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "   " } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(input.getAttribute("aria-invalid")).toBe("false");
    fireEvent.click(screen.getByRole("option", { name: /Account 252/ }));
    expect(screen.getByRole("button", { name: "Remove Account 252" })).toBeTruthy();
  });

  it("caps the watcher selection at six", () => {
    const ids = Array.from({ length: 7 }, (_, i) => "0x" + String(i).repeat(64));
    const props = sheetProps({}, alone, accountJson(null, 0));
    render(<PolicySheet {...props} watcherChoices={ids} labelOf={String} />);
    click("Watchtowers");
    const input = screen.getByRole("combobox");
    for (const id of ids.slice(0, 6)) {
      fireEvent.change(input, { target: { value: id } });
      click("Add");
    }
    expect(input).toHaveProperty("disabled", true);
    fireEvent.click(screen.getAllByRole("button", { name: /Remove / })[0]!);
    expect(input).toHaveProperty("disabled", false);
  });

  it("shows removed rules only in Changes and unchanged rules only in Full policy", async () => {
    const account = accountJson(null, 0);
    account.policy_state.in_force.transfer_triplets.push({ owner_threshold: 1, guardian_required: false, delay: "ten_minutes" });
    renderSheet(signerMock(), alone, account);
    click(/Edit Transfers rule 2/);
    click("Remove");
    click("Review changes");
    await screen.findByText("− 1 owner · 10 min");
    expect(screen.queryByText("Transfer rule 1")).toBeNull();
    click("Full policy");
    expect(screen.getByText("Transfer rule 1")).toBeTruthy();
    expect(screen.queryByText("Transfer rule 2")).toBeNull();
  });

  it("shows only changed watchtowers, then the complete proposed list with copyable addresses", async () => {
    const account = accountJson(null, 0);
    const kept = "0x" + "cd".repeat(32);
    const added = "0x" + "fe".repeat(32);
    account.policy_state.in_force.watchers = [TOWER, kept];
    renderSheet(signerMock(), alone, account);
    click("Watchtowers");
    click("Remove Account 252");
    fireEvent.change(screen.getByRole("combobox"), { target: { value: added } });
    click("Add");
    click("Review changes");
    await screen.findByText("− Account 252");
    expect(screen.getByText("+ " + added)).toBeTruthy();
    expect(document.body.textContent).not.toContain(kept);
    fireEvent.click(screen.getByText("Watchtowers"));
    expect(screen.getByText(TOWER)).toBeTruthy();
    expect(screen.getByText(added)).toBeTruthy();
    click("Full policy");
    expect(screen.getByText(kept)).toBeTruthy();
    expect(screen.getByText(added)).toBeTruthy();
    expect(screen.queryByText(TOWER)).toBeNull();
  });

  it("keeps the reviewed key slots across polls, including every key the rotation drops", async () => {
    const signer = rotatingSignerMock();
    const account = accountJson(null, 0);
    const other = "0x" + "53".repeat(32);
    const second = "0x" + "ad".repeat(32);
    const keys = account.policy_state.in_force.keys;
    keys[0]![1] = { scheme: "slh_dsa_sha2_128s", public_key: other };
    keys.push([{ scheme: "slh_blake2s_128f", public_key: second }, null]);
    const props = sheetProps(signer, alone, account);
    const { rerender } = render(<PolicySheet {...props} />);
    click("Security");
    fireEvent.click(screen.getByLabelText("Replace signing key"));
    click("Review changes");
    await screen.findByRole("button", { name: "Confirm" });
    rerender(<PolicySheet {...props} myAccount={parseAccount(ME, accountJson(null, 0))} />);
    for (const key of [ME, other, second, NEW_PUBLIC_KEY]) expect(screen.getByText(key)).toBeTruthy();
    for (const name of ["SLH-DSA-SHA2-128s", "SLH-BLAKE2s-128f"]) expect(document.body.textContent).toContain(name);
    expect(document.body.textContent).not.toMatch(/Scheme \d/);
    click("Full policy");
    for (const key of [ME, other, second]) expect(screen.queryByText(key)).toBeNull();
    expect(screen.getByText(NEW_PUBLIC_KEY)).toBeTruthy();
    click("Changes 1");
    expect(screen.getByText(other)).toBeTruthy();
    click("Confirm");
    await waitFor(() => expect(props.onSent).toHaveBeenCalledTimes(1));
    expect(signer.signAction.mock.calls[0]?.[1]).toBe(signer.previewAction.mock.calls[0]?.[1]);
  });

  it("refreshes the form when the active policy changes", () => {
    const props = sheetProps({}, alone, accountJson(null, 0));
    const { rerender } = render(<PolicySheet {...props} />);
    click(/Edit Transfers rule 1/);
    fireEvent.change(screen.getByLabelText("Delay"), { target: { value: "3" } });
    rerender(<PolicySheet {...sheetProps({}, alone, accountJson(null, 2))} />);
    click(/Edit Transfers rule 1/);
    expect(screen.getByLabelText("Delay")).toHaveProperty("value", "2");
  });

  it("uses an unchanged proposal to cancel and co-signs when the row requires it", async () => {
    const signer = signerMock();
    const onSent = renderSheet(signer, guarded, accountJson(GUARDIAN, 1));
    cancelAndReview();
    await screen.findByText("Your policy stays the same.");
    expect(screen.getByRole("button", { name: "Changes 0" })).toBeTruthy();
    expect(screen.queryByText("Signing key")).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: "Sign with both keys" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    const call = signer.signAction.mock.calls[0]!;
    expect(call[1].signingMode).toBe("both");
    expect(call[1].action).toMatchObject({ proposedPolicy: signer.previewAction.mock.calls[0]?.[2].policy });
    expect(call[2]).toEqual(guardianKey);
  });

  it("blocks an equal delay during the five minute spacing", async () => {
    renderSheet({}, alone, accountJson(null, 1, pending));
    cancelAndReview();
    expect(await screen.findByText(/Wait five minutes/)).toBeTruthy();
  });

  it("shows the expected refusal when sending a self guardian fault", async () => {
    const signer = signerMock();
    renderSheet(signer, alone, accountJson(null, 0), {
      checksOff: true, error: { code: 18, message: "INVALID_ACCOUNT_POLICY" },
    });
    fireEvent.click(screen.getByLabelText(/Names itself/));
    cancelAndReview();
    await screen.findByText("Guardian");
    expect(screen.queryByText("Your policy stays the same.")).toBeNull();
    expect(screen.getByText(ME)).toBeTruthy();
    fireEvent.click(await screen.findByRole("button", { name: "Send unchecked" }));
    expect(await screen.findByText("As expected")).toBeTruthy();
    expect(signer.signAction.mock.calls[0]?.[1].action).toMatchObject({ proposedPolicy: { guardian: ME } });
  });

  it("uses the pending index for a spacing fault with the guardian", async () => {
    const signer = signerMock();
    renderSheet(signer, guarded, accountJson(GUARDIAN, 1, pending), { checksOff: true });
    fireEvent.click(screen.getByLabelText(/Inside the spacing/));
    cancelAndReview();
    await screen.findByRole("button", { name: "Send unchecked" });
    expect(signer.previewAction.mock.calls[0]?.[1]).toMatchObject({ signingMode: "both", action: { tripletIndex: 0 } });
  });

  it("stops a co-signature when the guardian key is missing", async () => {
    renderSheet({}, alone, accountJson(GUARDIAN, 1));
    cancelAndReview();
    expect(await screen.findByText(/cannot co-sign/)).toBeTruthy();
  });

  it("distinguishes accidental no-op edits from deliberate cancellation", async () => {
    renderSheet({}, alone, accountJson(null, 0));
    expect(screen.getByRole("button", { name: "Review changes" })).toHaveProperty("disabled", true);
    click("Cancel transfers");
    expect(screen.getByRole("button", { name: "Review cancellation" })).toHaveProperty("disabled", false);
  });
});
