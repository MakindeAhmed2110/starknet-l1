// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActiveAccount } from "@/lib/accounts";
import { type AccountState, type DelayParams, NodeApi, parseAccount } from "@/lib/nodeApi";
import type { SentTransaction } from "@/lib/sentLog";
import type { ActionPreview, SignedAction } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

import { AlertSheet } from "./AlertSheet";

afterEach(cleanup);

const scheme = "SLH-BLAKE2s-128s";
const TOWER = "0x" + "0b".repeat(32);
const tower: ActiveAccount = {
  label: "Account 252",
  badge: "252",
  address: TOWER,
  key: { kind: "seed", scheme, seed: "0x" + "09".repeat(48) },
};

const PARAMS: DelayParams = {
  maxOwnerDelaySecs: 172_800,
  maxRecoveryDelaySecs: 604_800,
  timeGridSecs: 60,
  alertDelaysSecs: [300, 600, 1_200],
  watchtowers: [TOWER],
  maxConfigChangeTip: "10",
  maxAlertTip: "10",
};

/** The watchtower as the node writes it, at timestamp 1,050, with `alert` the one it raised last. */
function accountJson(alert: unknown = null) {
  const definition = {
    key_hashes: ["0x" + "11".repeat(32)],
    threshold: 1,
    transfer_delay_seconds: 0,
    owner_delay_seconds: 0,
    recovery_delay_seconds: null,
    watchtowers: [],
    guardian: null,
  };
  return {
    tip: { hash: "0x" + "22".repeat(32), height: 119 },
    exists: true,
    balance: "1000000000",
    nonce: 4,
    pool_tx: null,
    config: {
      timestamp: 1_050,
      stored: definition,
      in_force: definition,
      cancel_count: 0,
      pending_change: null,
      transfers_blocked: false,
    },
    alert,
  };
}

const preview: ActionPreview = {
  waits: false,
  bodyBytes: 60,
  gas: 40_000,
  leastGas: 40_000,
  maxGas: 40_000,
  totalAmount: "0",
  maxFee: "80000",
  feeAtBasePrice: "80000",
  burnedAtBasePrice: "40000",
  tipAtBasePrice: "40000",
  balanceAfter: "999920000",
};
const signed: SignedAction = { hash: "0x" + "cd".repeat(32), raw: "0x0a0b0c", bodyBytes: 60, transactionBytes: 8_000, signingMs: 260 };

function node(account: unknown, error?: { code: number; message: string; data?: unknown }): typeof fetch {
  return (async (_url: string | URL | Request, init?: RequestInit) => {
    const calls = JSON.parse(String(init?.body)) as { id: number; method: string }[];
    const answers = calls.map((call) =>
      call.method === "spq_submitTransaction"
        ? error === undefined
          ? { jsonrpc: "2.0", id: call.id, result: { hash: signed.hash, status: "pool" } }
          : { jsonrpc: "2.0", id: call.id, error }
        : call.method === "spq_getTip"
          ? { jsonrpc: "2.0", id: call.id, result: { hash: "0x" + "22".repeat(32), height: 119, timestamp: 2_000, next_base_price: "1" } }
          : { jsonrpc: "2.0", id: call.id, result: account },
    );
    return new Response(JSON.stringify(answers), { status: 200 });
  }) as typeof fetch;
}

function sheetProps(
  signer: Partial<SignerClient>,
  nodeAccount: ReturnType<typeof accountJson>,
  options: { checksOff?: boolean; error?: { code: number; message: string; data?: unknown } } = {},
) {
  const myAccount: AccountState = parseAccount(TOWER, nodeAccount);
  return {
    api: new NodeApi("https://node.test/v0", node(nodeAccount, options.error)),
    signer: signer as SignerClient,
    networkId: 1,
    scheme,
    delayParams: PARAMS,
    me: tower,
    myAccount,
    nextBasePrice: "1",
    checksOff: options.checksOff ?? false,
    onClose: () => {},
    onSent: vi.fn<(sent: SentTransaction) => void>(),
  };
}

function renderSheet(
  signer: Partial<SignerClient>,
  nodeAccount: ReturnType<typeof accountJson>,
  options: { checksOff?: boolean; error?: { code: number; message: string; data?: unknown } } = {},
) {
  const props = sheetProps(signer, nodeAccount, options);
  render(<AlertSheet {...props} />);
  return props.onSent;
}

describe("AlertSheet", () => {
  it("raises an alert, signed by the watchtower alone, and says until when it holds", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ previewAction, signAction }, accountJson());

    expect(screen.getByText("This watchtower has raised no alert.")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Level 2: 10 min"));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Raise the alert to Level 2: 10 min");
    // From the tip's 1,050 at the earliest: 1,650 on the grid of 60 is 1,680, 00:28:00 UTC.
    expect(screen.getByText(/until 00:28:00 UTC at the earliest/)).toBeTruthy();
    const request = previewAction.mock.calls[0]?.[1];
    expect(request).toEqual({
      network: 1,
      nonce: 4,
      price: "2",
      priority: "1",
      signerSet: "owner",
      action: { kind: "alert", level: 2 },
    });

    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(signAction).toHaveBeenCalledWith(tower.key, request);
    expect(onSent.mock.calls[0]?.[0]).toMatchObject({ kind: "alert", nonce: 4, alertLevel: 2, transfers: [], amount: "0" });
  });

  it("signs the request it reviewed, at the price shown, when the base price moves before Confirm", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const props = sheetProps({ previewAction, signAction }, accountJson());
    const { rerender } = render(<AlertSheet {...props} />);
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Raise the alert to Level 1: 5 min");
    rerender(<AlertSheet {...props} nextBasePrice="5" />);
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(props.onSent).toHaveBeenCalledTimes(1));
    expect(signAction.mock.calls[0]?.[1]).toBe(previewAction.mock.calls[0]?.[1]);
    expect(signAction.mock.calls[0]?.[1]).toMatchObject({ price: "2" });
  });

  it("raises an alert from the tip's time when the node reports no config for the watchtower", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    renderSheet({ previewAction }, { ...accountJson(), nonce: 0, config: null } as unknown as ReturnType<typeof accountJson>);
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Raise the alert to Level 1: 5 min");
    // From the tip's 2,000: 2,300 on the grid of 60 is 2,340, 00:39:00 UTC.
    expect(screen.getByText(/until 00:39:00 UTC at the earliest/)).toBeTruthy();
    // No config read, so none to give the signer.
    expect(previewAction.mock.calls[0]?.[2]?.definition).toBeUndefined();
    expect(previewAction.mock.calls[0]?.[1]).toMatchObject({ nonce: 0, action: { kind: "alert", level: 1 } });
  });

  it("shows the active alert, offers only the levels above it, and stops one that is not above", async () => {
    // Level 2 raised at 1,000, until 1,620: active at 1,050.
    const nodeAccount = accountJson({ level: 2, raised_at: 1_000, expires_at: 1_620 });
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    renderSheet({ previewAction }, nodeAccount);
    expect(screen.getByText(/An alert is active: Level 2: 10 min, raised at 00:16:40 UTC, until 00:27:00 UTC/)).toBeTruthy();
    const level2 = screen.getByLabelText(/Level 2: 10 min/) as HTMLInputElement;
    const level3 = screen.getByLabelText(/Level 3: 20 min/) as HTMLInputElement;
    expect(level2.disabled).toBe(true);
    expect(level3.checked).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Raise the alert to Level 3: 20 min");
    // Risen while active: it keeps 1,000, so 2,200, on the grid 2,220, 00:37:00 UTC.
    expect(screen.getByText(/until 00:37:00 UTC at the earliest/)).toBeTruthy();
  });

  it("picks no level and keeps Review off while the active alert is at the top level", async () => {
    const nodeAccount = accountJson({ level: 3, raised_at: 1_000, expires_at: 2_220 });
    renderSheet({}, nodeAccount);
    const levels = screen.getAllByRole("radio", { name: /Level \d/ }) as HTMLInputElement[];
    expect(levels.map((each) => [each.checked, each.disabled])).toEqual([
      [false, true],
      [false, true],
      [false, true],
    ]);
    expect((screen.getByRole("button", { name: "Review" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("with the checks off, sends a level not above the active alert and expects the node's refusal", async () => {
    const nodeAccount = accountJson({ level: 2, raised_at: 1_000, expires_at: 1_620 });
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ previewAction, signAction }, nodeAccount, {
      checksOff: true,
      error: { code: 39, message: "alert level 2 is not above the active level 2", data: { reason: "ALERT_NOT_ABOVE_ACTIVE" } },
    });
    fireEvent.click(screen.getByLabelText(/Not above the active alert/));
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Raise the alert to Level 2: 10 min");
    expect(screen.getByText(/Refused: An alert at level 2 is active/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(previewAction.mock.calls[0]?.[1].action).toEqual({ kind: "alert", level: 2 });
    expect(onSent.mock.calls[0]?.[0]).toMatchObject({ kind: "alert", alertLevel: 2, fault: "Not above the active alert" });
    expect(await screen.findByText("As expected")).toBeTruthy();
  });

  it("stops an alert of an account that is not a watchtower", async () => {
    // The wallet opens the sheet only for a watchtower; the review checks the whitelist again.
    const previewAction = vi.fn<SignerClient["previewAction"]>();
    const other = { ...tower, address: "0x" + "0c".repeat(32) };
    render(
      <AlertSheet
        api={new NodeApi("https://node.test/v0", node(accountJson()))}
        signer={{ previewAction } as unknown as SignerClient}
        networkId={1}
        scheme={scheme}
        delayParams={PARAMS}
        me={other}
        myAccount={parseAccount(other.address, accountJson())}
        nextBasePrice="1"
        checksOff={false}
        onClose={() => {}}
        onSent={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    expect(await screen.findByText(/takes alerts from its watchtowers alone/)).toBeTruthy();
    expect(previewAction).not.toHaveBeenCalled();
  });
});
