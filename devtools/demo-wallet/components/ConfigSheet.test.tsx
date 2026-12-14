// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActiveAccount } from "@/lib/accounts";
import { type AccountState, type DelayParams, NodeApi, parseAccount } from "@/lib/nodeApi";
import type { SentTransaction } from "@/lib/sentLog";
import type { ActionPreview, SignedAction } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

import { NO_CHANGE } from "@/lib/configChange";
import { ConfigSheet, PendingNote } from "./ConfigSheet";

afterEach(cleanup);

const scheme = "SLH-BLAKE2s-128s";
const ME = "0x" + "aa".repeat(32);
const GUARDIAN = "0x" + "00".repeat(32);
const TOWER = "0x" + "0b".repeat(32);
const guardianKey = { kind: "seed" as const, scheme, seed: "0x" + "01".repeat(48) };
const alone: ActiveAccount = {
  label: "My account 1",
  badge: "M1",
  address: ME,
  key: { kind: "seed", scheme, seed: "0x" + "09".repeat(48) },
};
const guarded: ActiveAccount = { ...alone, guardian: { address: GUARDIAN, label: "Account 0", key: guardianKey } };

const PARAMS: DelayParams = {
  maxOwnerDelaySecs: 172_800,
  maxRecoveryDelaySecs: 604_800,
  timeGridSecs: 60,
  alertDelaysSecs: [600],
  watchtowers: [TOWER],
  maxConfigChangeTip: "10",
  maxAlertTip: "10",
};

/** A definition as the node writes it. */
function definitionJson(guardian: string | null, delay: number) {
  return {
    key_hashes: ["0x" + "11".repeat(32)],
    threshold: 1,
    transfer_delay_seconds: delay,
    owner_delay_seconds: delay,
    recovery_delay_seconds: null,
    watchtowers: [],
    guardian,
  };
}

/** An account as the node writes it, at timestamp 1,050, with `pending` the change it requested last. */
function accountJson(guardian: string | null, delay: number, pending: unknown = null) {
  return {
    tip: { hash: "0x" + "22".repeat(32), height: 119 },
    exists: true,
    balance: "1000000000",
    nonce: 4,
    pool_tx: null,
    config: {
      timestamp: 1_050,
      stored: definitionJson(guardian, delay),
      in_force: definitionJson(guardian, delay),
      cancel_count: 1,
      pending_change: pending,
      transfers_blocked: pending !== null,
    },
  };
}

const preview: ActionPreview = {
  waits: false,
  bodyBytes: 100,
  declarationGas: null,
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
      if (call.method === "spq_getTransactionStatus") {
        return { jsonrpc: "2.0", id: call.id, result: { tip: { hash: "0x" + "22".repeat(32), height: 119 }, status: "unknown" } };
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
    transferDelays: { minSecs: 120, maxSecs: 172_800 },
    delayParams: PARAMS,
    me: account,
    myAccount,
    nextBasePrice: "1",
    checksOff: options.checksOff ?? false,
    labelOf: (address: string) => (address === TOWER ? "Account 252" : address === GUARDIAN ? "Account 0" : address),
    onClose: () => {},
    onSent,
  };
}

function renderSheet(...args: Parameters<typeof sheetProps>) {
  const props = sheetProps(...args);
  render(<ConfigSheet {...props} />);
  return props.onSent;
}

describe("PendingNote", () => {
  it("names no time for a change that is due, which an alert may have held past its due time", () => {
    const pending = { change: { ...NO_CHANGE, ownerDelaySeconds: 600 }, signerSet: "owner" as const, requestedAt: 1_000, ownDueTime: 1_200, heldUntil: undefined, due: true };
    const { container } = render(<PendingNote pending={pending} labelOf={(address) => address} />);
    expect(container.textContent).toBe("In force: Owner delay: 10 min.");
  });
});

describe("ConfigSheet", () => {
  it("says Config needs a node that reports the account's config", () => {
    const nodeAccount = { ...accountJson(null, 0), config: null };
    renderSheet({}, alone, nodeAccount as unknown as ReturnType<typeof accountJson>);
    expect(screen.getByText(/The node reported no config for this account/)).toBeTruthy();
  });

  it("sends the fields that changed, signed by the owner of an account without a guardian", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ previewAction, signAction }, alone, accountJson(null, 0));

    fireEvent.change(screen.getByLabelText("Transfer delay, in seconds"), { target: { value: "300" } });
    // The node refuses a transfer delay above the owner delay.
    fireEvent.change(screen.getByLabelText("Owner delay, in seconds"), { target: { value: "300" } });
    fireEvent.click(screen.getByLabelText("Account 252"));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Transfer delay: 5 min");
    expect(screen.getByText("Watchtowers: Account 252")).toBeTruthy();
    // No owner delay in force: a change the owner signs is in force in the block that includes it.
    expect(screen.getByText(/It takes effect in the block that includes it/)).toBeTruthy();
    const request = previewAction.mock.calls[0]?.[1];
    expect(request).toEqual({
      network: 1,
      nonce: 4,
      price: "2",
      priority: "1",
      signerSet: "owner",
      action: {
        kind: "changeDefinition",
        change: {
          keyHashes: null,
          threshold: null,
          transferDelaySeconds: 300,
          ownerDelaySeconds: 300,
          recoveryDelay: null,
          watchtowers: [TOWER],
          guardian: null,
        },
      },
    });

    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(signAction).toHaveBeenCalledWith(alone.key, request, undefined);
    expect(onSent.mock.calls[0]?.[0]).toMatchObject({
      kind: "change",
      nonce: 4,
      transfers: [],
      change: ["Transfer delay: 5 min", "Owner delay: 5 min", "Watchtowers: Account 252"],
      gas: 60_000,
    });
  });

  it("signs the request it reviewed, at the price shown, when the base price moves before Confirm", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const props = sheetProps({ previewAction, signAction }, alone, accountJson(null, 0));
    const { rerender } = render(<ConfigSheet {...props} />);
    fireEvent.click(screen.getByLabelText(/Cancel the waiting transfers/));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Cancels the account's delayed transfers, and changes nothing else");
    rerender(<ConfigSheet {...props} nextBasePrice="5" />);
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(props.onSent).toHaveBeenCalledTimes(1));
    expect(signAction.mock.calls[0]?.[1]).toBe(previewAction.mock.calls[0]?.[1]);
    expect(signAction.mock.calls[0]?.[1]).toMatchObject({ price: "2" });
  });

  it("lets the form follow at most MAX_WATCHTOWERS of a longer list, unless the checks are off", () => {
    const towers = Array.from({ length: 9 }, (_, index) => "0x" + (index + 16).toString(16).padStart(64, "0"));
    const props = { ...sheetProps({}, alone, accountJson(null, 0)), delayParams: { ...PARAMS, watchtowers: towers }, labelOf: (address: string) => address };
    const { rerender } = render(<ConfigSheet {...props} />);
    const box = (address: string) => screen.getByLabelText(address) as HTMLInputElement;
    towers.slice(0, 8).forEach((address) => fireEvent.click(box(address)));
    expect(towers.slice(0, 8).every((address) => box(address).checked)).toBe(true);
    expect(box(towers[8] as string).disabled).toBe(true);
    expect(screen.getByText("A config follows at most 8 of them.")).toBeTruthy();
    // Unchecking one makes room again.
    fireEvent.click(box(towers[0] as string));
    expect(box(towers[8] as string).disabled).toBe(false);
    fireEvent.click(box(towers[0] as string));
    rerender(<ConfigSheet {...props} checksOff />);
    expect(box(towers[8] as string).disabled).toBe(false);
  });

  it("seeds the form again from a config that comes into force while it is open", () => {
    const props = sheetProps({}, alone, accountJson(null, 0));
    const { rerender } = render(<ConfigSheet {...props} />);
    const field = (label: string) => (screen.getByLabelText(label) as HTMLInputElement).value;
    expect(field("Transfer delay, in seconds")).toBe("0");
    // A poll at the same config keeps what was typed.
    fireEvent.change(screen.getByLabelText("Owner delay, in seconds"), { target: { value: "600" } });
    rerender(<ConfigSheet {...props} myAccount={parseAccount(ME, accountJson(null, 0))} />);
    expect(field("Owner delay, in seconds")).toBe("600");
    // A change falls due: the fields are the config in force now.
    rerender(<ConfigSheet {...props} myAccount={parseAccount(ME, accountJson(null, 300))} />);
    expect(field("Transfer delay, in seconds")).toBe("300");
    expect(field("Owner delay, in seconds")).toBe("300");
  });

  it("cancels the waiting transfers of an account with a guardian, co-signed, and says how long it waits", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ previewAction, signAction }, guarded, accountJson(GUARDIAN, 180));

    fireEvent.click(screen.getByLabelText(/Cancel the waiting transfers/));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Cancels the account's delayed transfers, and changes nothing else");
    // Requested at the tip's 1,050 at the earliest: 1,050 + 180 rounded up to the grid of 60.
    expect(screen.getByText(/It waits 3 min from the block that includes it: due at 00:21:00 UTC at the earliest/)).toBeTruthy();
    expect(previewAction.mock.calls[0]?.[2]).toMatchObject({
      definition: { transferDelaySeconds: 180, guardian: GUARDIAN },
      guardianDefinition: { guardian: null },
    });

    fireEvent.click(screen.getByRole("button", { name: "Sign with both keys" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(signAction.mock.calls[0]?.[1]).toMatchObject({ signerSet: "both", action: { kind: "changeDefinition" } });
    expect(signAction.mock.calls[0]?.[2]).toBe(guardianKey);
    expect(onSent.mock.calls[0]?.[0]).toMatchObject({ kind: "change", coSignedBy: "Account 0" });
  });

  it("stops a change of the same signers inside the spacing after the one that waits, and says until when", async () => {
    const pending = {
      change: {},
      signer_set: "both",
      requested_at: 1_000,
      own_due_time: 1_200,
      held_until: null,
      due: false,
    };
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    renderSheet({ previewAction }, guarded, accountJson(GUARDIAN, 180, pending));
    expect(screen.getByText(/A change waits, signed by the owner and the guardian/)).toBeTruthy();

    fireEvent.click(screen.getByLabelText(/Cancel the waiting transfers/));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText(/replaces the one that waits only from 00:19:00 UTC/);
    expect(previewAction).not.toHaveBeenCalled();
  });

  it("with the checks off, signs as the owner alone under a co-signed change and shows the node's refusal as expected", async () => {
    const pending = {
      change: {},
      signer_set: "both",
      requested_at: 1_000,
      own_due_time: 1_200,
      held_until: null,
      due: false,
    };
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    renderSheet({ previewAction, signAction }, guarded, accountJson(GUARDIAN, 180, pending), {
      checksOff: true,
      error: { code: 32, message: "CHANGE_WEAKER_THAN_PENDING", data: { pending_signer_set: "both" } },
    });

    fireEvent.click(screen.getByLabelText(/Cancel the waiting transfers/));
    fireEvent.click(screen.getByLabelText(/Weaker than the change that waits/));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText(/Refused: The change that waits was signed by the owner and the guardian/);

    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));
    await screen.findByText("As expected");
    expect(signAction.mock.calls[0]?.[1]).toMatchObject({ signerSet: "owner" });
    expect(signAction.mock.calls[0]?.[2]).toBeUndefined();
  });

  it("with the checks off, previews an owner-only form that the spacing fault signs with both keys with the guardian's definition", async () => {
    const pending = {
      change: {},
      signer_set: "both",
      requested_at: 1_000,
      own_due_time: 1_200,
      held_until: null,
      due: false,
    };
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    renderSheet({ previewAction }, guarded, accountJson(GUARDIAN, 180, pending), { checksOff: true });

    fireEvent.click(screen.getByLabelText(/Cancel the waiting transfers/));
    fireEvent.click(screen.getByLabelText(/The owner alone/));
    fireEvent.click(screen.getByLabelText(/Inside the spacing/));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await waitFor(() => expect(previewAction).toHaveBeenCalledTimes(1));
    expect(previewAction.mock.calls[0]?.[1]).toMatchObject({ signerSet: "both" });
    expect(previewAction.mock.calls[0]?.[2]).toMatchObject({ guardianDefinition: { guardian: null } });
  });

  it("with the checks off, stops the spacing fault that would co-sign when the wallet has no key of the guardian", async () => {
    const pending = { change: {}, signer_set: "both", requested_at: 1_000, own_due_time: 1_200, held_until: null, due: false };
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const keyless: ActiveAccount = { ...alone, guardian: { address: GUARDIAN, label: "Account 0", key: undefined } };
    renderSheet({ previewAction }, keyless, accountJson(GUARDIAN, 180, pending), { checksOff: true });

    fireEvent.click(screen.getByLabelText(/Cancel the waiting transfers/));
    fireEvent.click(screen.getByLabelText(/The owner alone/));
    fireEvent.click(screen.getByLabelText(/Inside the spacing/));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("This account's guardian is one whose key this wallet cannot derive, so it cannot co-sign.");
    expect(previewAction).not.toHaveBeenCalled();
  });

  it("stops a change that changes nothing, and points at the cancel", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    renderSheet({ previewAction }, alone, accountJson(null, 0));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText(/Nothing differs from the config in force/);
    expect(previewAction).not.toHaveBeenCalled();
  });
});
