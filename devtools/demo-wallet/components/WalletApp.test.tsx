// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NodeApi } from "@/lib/nodeApi";
import { WalletApp } from "./WalletApp";

/** The fake chain's tip hash. */
let tipHash = "0x" + "22".repeat(32);
const watchedAddress = "0x" + "ab".repeat(32);
/** How many accounts the fake node says it funds. */
let fundedAccounts = 512;
/** The transaction versions the fake node accepts. */
let txVersions = [1];
/** Whether the fake node answers spq_getBlock with its blocks, a minute apart. */
let servesBlocks = false;
/** Whether the fake node's block reads fail, while every other read answers. */
let blocksDown = false;
/** Whether the fake node answers each block read in a batch with an error, the batch itself answering. */
let blockItemsFail = false;
/** How long the fake node takes to answer a block read, in milliseconds. */
let blockReadMs = 0;
/** The fake chain's tip height; its tip block holds the one transaction, paying `watchedAddress`. */
let chainTip = 10;
const sender = "0x" + "cc".repeat(32);
/** The balance the fake node gives every account. */
let accountBalance = "250000";
/**
 * When set, the height of the block that includes `delayedHash`, a transfer to `releaseRecipient`
 * that waits, which the tip block releases in place of holding the usual payment.
 */
let delayedAt: number | undefined;
let releaseRecipient = watchedAddress;
/** What the fake node answers for the status of `delayedHash`: included, absent, or an error. */
let delayedStatus: "included" | "absent" | "fails" = "included";
/** How many more transactions, unknown to the node, the tip block lists as released after `delayedHash`. */
let extraReleases = 0;
/** A newer block that lists `crowdReleases` released transactions, unknown to the node, and not `delayedHash`. */
let crowdAt: number | undefined;
/** The block that releases `delayedHash`; the tip when unset. */
let releaseHeight: number | undefined;
let crowdReleases = 0;
/** Heights the fake node answers `null` for, as if it had no block there. */
let missingHeights = new Set<number>();
/** The change every account's config reports waiting, as `spq_getAccount` gives it; `null` for none. */
let pendingChange: Record<string, unknown> | null = null;
/** The watchtowers every account's config in force follows. */
let followedTowers: string[] = [];
/** Each account's alert, as `spq_getAccount` gives it, by address; `null` for none. */
let alerts: Record<string, unknown> = {};
/** The addresses whose account reads the fake node answers with an error. */
let failingAccounts = new Set<string>();
/** The network's `delay_params`, if the fake node reports any. */
let delayParams: Record<string, unknown> | undefined;
const FULL_DELAY_PARAMS = {
  max_config_change_tip: "10",
  max_alert_tip: "10",
};
const row = { owner_threshold: 1, guardian_required: false, delay: 0 };
const policy = {
  keys: [{ slots: [{ scheme_type: 2, public_key: sender }] }],
  transfer_triplets: [row], change_config_triplets: [row], threshold_as_guardian: 1,
  threshold_as_watcher: null, guardian: null, watchers: [],
};
let towers = new Set<string>();
const delayedHash = "0x" + "88".repeat(32);

function blockHash(height: number): string {
  return height === chainTip ? tipHash : "0x" + height.toString(16).padStart(64, "0");
}

function fakeBlock(height: number): unknown {
  const transactions =
    delayedAt !== undefined
      ? height === delayedAt
        ? [
            {
              hash: delayedHash,
              sender,
              nonce: "3",
              price: "2",
              priority: "1",
              action: { transfers: [{ recipient: releaseRecipient, amount: "700" }] },
            },
          ]
        : []
      : height === chainTip
      ? [
          {
            hash: "0x" + "77".repeat(32),
            sender,
            nonce: "4",
            price: "2",
            priority: "1",
            action: { transfers: [{ recipient: watchedAddress, amount: "2500000" }] },
          },
        ]
      : [];
  return {
    hash: blockHash(height),
    height: String(height),
    // Genesis has no parent; its field holds a hash all the same.
    parent_hash: height === 0 ? "0x" + "ff".repeat(32) : blockHash(height - 1),
    timestamp: String(Math.floor(Date.now() / 1_000) - (chainTip - height) * 60),
    gas_used: String(53_128 * transactions.length),
    base_price: "1",
    reward_address: "0x" + "00".repeat(31) + "01",
    tx_list_commitment: "0x" + "00".repeat(32),
    tx_entries: transactions.map(({ hash, sender, nonce, price, priority, action }) => ({
      tx_hash: hash, sender_signers: [], guardian_signers: [], effect: hash === delayedHash ? "delayed" : "paid",
      body: { version: 1, sender, nonce, price, priority, action: "transfer", triplet_index: 0, transfers: action.transfers },
    })),
    releases:
      delayedAt !== undefined && height === crowdAt
        ? Array.from({ length: crowdReleases }, (_, index) => ({
            tx_hash: "0x" + (1_000 + index).toString(16).padStart(64, "0"),
            outcome: "accepted",
          }))
        : delayedAt !== undefined && height === (releaseHeight ?? chainTip)
        ? [
            { tx_hash: delayedHash, outcome: "accepted" },
            ...Array.from({ length: extraReleases }, (_, index) => ({
              tx_hash: "0x" + (index + 1).toString(16).padStart(64, "0"),
              outcome: "accepted",
            })),
          ]
        : [],
  };
}

/** A signer worker that never answers: this flow watches an address and signs nothing. */
class SilentWorker {
  onmessage: unknown = null;
  onerror: unknown = null;
  onmessageerror: unknown = null;
  postMessage(): void {}
  terminate(): void {}
}

/** A signer worker that fails as soon as the page asks it anything. */
class BrokenWorker extends SilentWorker {
  override postMessage(): void {
    (this.onerror as (event: { message: string; preventDefault: () => void }) => void)({
      message: "the wasm did not load",
      preventDefault: () => {},
    });
  }
}

/**
 * A signer worker that cannot load a funded key, and makes keys from seeds: the wallet's
 * account fails to load, and a new one succeeds.
 */
class FundedKeysFailWorker extends SilentWorker {
  override postMessage(sent?: unknown): void {
    const message = sent as { id: number; op: string; key?: { kind: string } };
    const reply = (data: unknown): void => {
      setTimeout(() => (this.onmessage as (event: { data: unknown }) => void)({ data }), 0);
    };
    switch (message.op) {
      case "seedLength":
        return reply({ id: message.id, ok: true, value: 48 });
      case "loadKey":
        return message.key?.kind === "funded"
          ? reply({ id: message.id, ok: false, error: "no funded keys here" })
          : reply({ id: message.id, ok: true, value: { address: "0x" + "aa".repeat(32), publicKey: "0x00", scheme: "SLH-BLAKE2s-128s", loadMs: 0 } });
      default:
        return reply({ id: message.id, ok: false, error: `no ${message.op} here` });
    }
  }
}

/**
 * A signer worker that derives funded account `index` at the address `0x` and `index` in 64 hex
 * digits, one of odd index with account 0 as its guardian, as a devnet's.
 */
class FundedKeysWorker extends SilentWorker {
  override postMessage(sent?: unknown): void {
    const message = sent as { id: number; op: string; key?: { kind: string; index?: number } };
    const reply = (data: unknown): void => {
      setTimeout(() => (this.onmessage as (event: { data: unknown }) => void)({ data }), 0);
    };
    if (message.op === "previewAction") {
      return reply({ id: message.id, ok: true, value: { gas: 60_000, maxFee: "120000", balanceAfter: "130000" } });
    }
    if (message.op === "signAction") {
      return reply({ id: message.id, ok: true, value: { hash: delayedHash, raw: "0x01", signingMs: 25 } });
    }
    if (message.op === "loadKey" && message.key?.kind === "funded" && message.key.index !== undefined) {
      const address = "0x" + message.key.index.toString(16).padStart(64, "0");
      const guardian = message.key.index % 2 === 1 ? "0x" + "0".repeat(64) : null;
      const setup = guardian && {
        guardian, transferTriplets: [{ delay: 1, ownerThreshold: 1, guardianRequired: true }],
        changeConfigTriplets: [{ delay: 1, ownerThreshold: 1, guardianRequired: false }],
      };
      return reply({
        id: message.id,
        ok: true,
        value: { address, keySlot: { schemeType: 2, publicKey: address }, publicKey: address, scheme: "SLH-BLAKE2s-128s", guardian, setup, loadMs: 0 },
      });
    }
    reply({ id: message.id, ok: false, error: `no ${message.op} here` });
  }
}

/**
 * A node at height 10 whose account reads fail while `accountsDown` is set, and which answers
 * the network read only once `networkGate` resolves.
 */
function fakeNode(networkGate: Promise<void> = Promise.resolve()) {
  const node = { accountsDown: true, accountReads: 0, statusReads: 0, blockReads: 0, blockReadsInFlight: 0, mostBlockReadsInFlight: 0 };
  const fetchImpl = (async (_url: string | URL | Request, init?: RequestInit) => {
    const calls = JSON.parse(String(init?.body)) as {
      id: number;
      method: string;
      params?: Record<string, unknown>;
    }[];
    if (calls.some((call) => call.method === "spq_getNetwork")) {
      await networkGate;
    }
    const readsBlocks = calls.some((call) => call.method === "spq_getBlock");
    if (blocksDown && readsBlocks) {
      throw new TypeError("Failed to fetch");
    }
    if (readsBlocks) {
      node.blockReads += 1;
      node.blockReadsInFlight += 1;
      node.mostBlockReadsInFlight = Math.max(node.mostBlockReadsInFlight, node.blockReadsInFlight);
      // Slow enough for a second read to be asked for while this one runs.
      await new Promise((resolve) => setTimeout(resolve, blockReadMs));
      node.blockReadsInFlight -= 1;
    }
    node.statusReads += calls.filter((call) => call.method === "spq_getTransactionStatus").length;
    if (calls.some((call) => call.method === "spq_getAccount")) {
      node.accountReads += 1;
      if (node.accountsDown) throw new TypeError("Failed to fetch");
    }
    const answers = calls.map((call) =>
      (blockItemsFail && call.method === "spq_getBlock") ||
      (delayedStatus === "fails" && call.method === "spq_getTransactionStatus") ||
      (call.method === "spq_getAccount" && failingAccounts.has(String(call.params?.address)))
        ? { jsonrpc: "2.0", id: call.id, error: { code: -32603, message: "Internal error" } }
        : { jsonrpc: "2.0", id: call.id, result: answer(call.method, call.params) },
    );
    return new Response(JSON.stringify(answers), { status: 200 });
  }) as typeof fetch;
  return { node, fetchImpl };
}

function answer(method: string, params: Record<string, unknown> | undefined): unknown {
  switch (method) {
    case "spq_getNetwork":
      return {
        api_version: "0.2.0",
        network_id: "1",
        genesis_hash: "0x" + "11".repeat(32),
        schemes: [2],
        tx_versions: txVersions,
        block_interval_seconds: "60",
        max_future_timestamp_seconds: "60",
        funded_accounts: String(fundedAccounts),
        node_commit: null,
        ...(delayParams === undefined ? {} : { delay_params: delayParams }),
      };
    case "spq_getTip":
      return { hash: tipHash, height: String(chainTip), timestamp: String(Math.floor(Date.now() / 1_000)), next_base_price: "1" };
    case "spq_getAccount":
      return {
        tip: { hash: tipHash, height: String(chainTip) },
        address: params?.address,
        exists: true,
        balance: accountBalance,
        nonce: "0",
        alert: alerts[String(params?.address)] ?? null,
        config: {
          pending_change: pendingChange,
          in_force: { ...policy, watchers: followedTowers, threshold_as_watcher: towers.has(String(params?.address)) ? 1 : null },
        },
      };
    case "spq_getTransactionStatus":
      return delayedAt !== undefined && delayedStatus === "included" && params?.hash === delayedHash
        ? { tip: { hash: tipHash, height: String(chainTip) }, inclusion: { hash: blockHash(delayedAt), height: String(delayedAt), position: 0, depth: String(chainTip - delayedAt + 1) }, delayed: { release_at: "1000", release_block: { height: String(releaseHeight ?? chainTip), hash: blockHash(releaseHeight ?? chainTip), depth: "1" }, outcome: "accepted", reason: null } }
        : { tip: { hash: tipHash, height: String(chainTip) }, inclusion: null };
    case "spq_getBlock": {
      // A height is asked for as its decimal string; a number is no block id.
      const blockId = params?.block_id;
      const height = typeof blockId === "string" && /^(0|[1-9][0-9]*)$/.test(blockId) ? Number(blockId) : undefined;
      // Unless asked for, no blocks: the chain panel stays empty, which most flows do not look at.
      return servesBlocks && height !== undefined && height <= chainTip && !missingHeights.has(height)
        ? fakeBlock(height)
        : null;
    }
    default:
      throw new Error(`the fake node has no ${method}`);
  }
}

describe("WalletApp", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.stubGlobal("Worker", SilentWorker);
    window.localStorage.clear();
    fundedAccounts = 512;
    txVersions = [1];
    servesBlocks = false;
    blocksDown = false;
    blockReadMs = 0;
    chainTip = 10;
    blockItemsFail = false;
    accountBalance = "250000";
    delayedAt = undefined;
    tipHash = "0x" + "22".repeat(32);
    delayedStatus = "included";
    extraReleases = 0;
    crowdAt = undefined;
    crowdReleases = 0;
    releaseHeight = undefined;
    missingHeights = new Set();
    delayParams = undefined;
    towers = new Set();
    pendingChange = null;
    followedTowers = [];
    alerts = {};
    failingAccounts = new Set();
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it("turns the checks off until the page reloads, with a band that says so", async () => {
    vi.stubGlobal("fetch", fakeNode().fetchImpl);
    const band = /^Checks off\. Send signs and submits what you build/;
    const { unmount } = render(<WalletApp />);
    const checks = screen.getByRole("group", { name: "Checks" });
    expect(within(checks).getByRole("button", { name: "On" })).toHaveProperty("ariaPressed", "true");
    expect(screen.queryByText(band)).toBeNull();

    fireEvent.click(within(checks).getByRole("button", { name: "Off" }));
    expect(screen.getByText(band)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Turn on" }));
    expect(screen.queryByText(band)).toBeNull();

    // Off, then the page reloads: the checks are on again.
    fireEvent.click(within(checks).getByRole("button", { name: "Off" }));
    unmount();
    render(<WalletApp />);
    expect(screen.queryByText(band)).toBeNull();
  });

  it("shows a failed read of a new watch entry, and reads it again at the next poll", async () => {
    const { node, fetchImpl } = fakeNode();
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);
    // The first poll reads the network and the tip; nothing is watched, so no account.
    await screen.findByRole("button", { name: /Block 10/ });
    expect(node.accountReads).toBe(0);

    fireEvent.change(screen.getByLabelText("Account to watch"), { target: { value: watchedAddress } });
    fireEvent.click(screen.getByRole("button", { name: "Watch" }));
    await screen.findByText("Cannot read the node: Failed to fetch");
    expect(node.accountReads).toBe(1);

    // The tip has not moved, and the next poll reads the account all the same.
    node.accountsDown = false;
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    await screen.findByText("250,000");
    expect(node.accountReads).toBe(2);
    expect(screen.queryByText("Cannot read the node: Failed to fetch")).toBeNull();
  });

  it("offers funded accounts only once the node says how many it funds", async () => {
    fundedAccounts = 256;
    let releaseNetwork = () => {};
    const { fetchImpl } = fakeNode(new Promise<void>((resolve) => (releaseNetwork = resolve)));
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    // Before the node answers, a range from the fallback of 512 would offer 500 to 510, which
    // this devnet does not fund.
    const picker = screen.getByLabelText("Or use an account funded at genesis") as HTMLSelectElement;
    expect(picker.disabled).toBe(true);
    expect([...picker.options].map((option) => option.value)).toEqual(["", "new"]);

    releaseNetwork();
    await screen.findByRole("button", { name: /Block 10/ });
    expect(picker.disabled).toBe(false);
    expect([...picker.options].map((option) => option.value)).toEqual([
      "",
      ...[244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 255].map((index) => `funded:${index}`),
      "new",
    ]);
    expect(screen.getByLabelText("Account to watch")).toHaveProperty("placeholder", "254, or an address");
  });

  it("drops a stored choice of the faucet, which the devnet does not offer a person", async () => {
    // 512 funded accounts: the faucet is the last even one, 510.
    const choiceKey = `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`;
    window.localStorage.setItem(choiceKey, JSON.stringify({ kind: "funded", index: 510 }));
    vi.stubGlobal("fetch", fakeNode().fetchImpl);
    render(<WalletApp />);

    await screen.findByRole("button", { name: /Block 10/ });
    // Dropped from storage as well, so the next read of the network does not choose it again.
    await vi.waitFor(() => expect(window.localStorage.getItem(choiceKey)).toBeNull());
    await screen.findByText("Start with an account");
    expect(screen.queryByLabelText("Switch account")).toBeNull();
  });

  it.each(["accepted", "unconfirmed"] as const)("holds an %s setup across reload until a successful status read allows retry", async (kind) => {
    const prefix = `spq-demo-wallet:1:${"0x" + "11".repeat(32)}`;
    window.localStorage.setItem(`${prefix}:choice`, JSON.stringify({ kind: "funded", index: 503 }));
    vi.stubGlobal("Worker", FundedKeysWorker);
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    const submit = vi.spyOn(NodeApi.prototype, "submitSigned").mockResolvedValue(
      kind === "accepted" ? { kind, hash: delayedHash, where: "pool" } : { kind, hash: delayedHash, reason: "timeout" },
    );
    // An unavailable read leaves setup in flight even if the account still has nonce zero.
    delayedStatus = "fails";
    const app = render(<WalletApp />);
    fireEvent.click(await screen.findByRole("button", { name: "Set up guardian" }));
    await screen.findByText("Guardian setup");
    await waitFor(() => expect(window.localStorage.getItem(`${prefix}:sent`)).toContain(delayedHash));
    app.unmount();
    const readsBeforeReload = node.statusReads;
    render(<WalletApp />);
    await waitFor(() => expect(node.statusReads).toBeGreaterThan(readsBeforeReload));
    const pending = await screen.findByRole("button", { name: "Setting up…" });
    expect(pending).toHaveProperty("disabled", true);
    fireEvent.click(pending);
    expect(submit).toHaveBeenCalledTimes(1);
    expect(screen.getByText("Guardian setup")).toBeDefined();

    // Once a poll confirms no inclusion, an evicted setup can be submitted again.
    delayedStatus = "absent";
    chainTip = 11;
    tipHash = "0x" + "23".repeat(32);
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    const retry = await screen.findByRole("button", { name: "Set up guardian" });
    expect(retry).toHaveProperty("disabled", false);
    expect(screen.getByText(/Submitting again may replace the earlier transaction/)).toBeDefined();
    expect(submit).toHaveBeenCalledTimes(1);
  });

  it.each(["included", "released", "dropped"])("rechecks an affected %s receipt and resumes tracking it if absent", async (state) => {
    const key = `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:sent`;
    const originalTip = tipHash;
    const inclusion = (height: number) => ({ kind: "included", height, blockHash: blockHash(height), position: 0, depth: 1 });
    const receipt = state === "included" ? inclusion(10) : {
      ...inclusion(4),
      delayed: { state, releaseAt: 1000, blockHeight: 10, reason: state === "dropped" ? "canceled" : undefined },
    };
    const transfer = {
      kind: "transfer", hash: delayedHash, fromLabel: "Account 503", from: sender, nonce: 3,
      transfers: [{ to: watchedAddress, amount: "700" }], amount: "700", gas: 60_000,
      maxFee: "120000", sentAt: 100, signingMs: 25, answer: { kind: "accepted", hash: delayedHash, where: "pool" },
    };
    const earlier = { ...transfer, hash: "0x" + "77".repeat(32), status: inclusion(3), sentAt: 50 };
    const log = [{ ...transfer, status: receipt }];
    if (state !== "included") log.push(earlier);
    window.localStorage.setItem(key, JSON.stringify(log));
    const stored = () => JSON.parse(window.localStorage.getItem(key)!)[0].status;
    servesBlocks = true;
    const { node, fetchImpl } = fakeNode();
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);
    await waitFor(() => expect(node.blockReads).toBe(1));
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(node.statusReads).toBe(0);

    // Replace block 10, or roll back to its parent without replacing any held block.
    if (state === "dropped") {
      tipHash = blockHash(9);
      chainTip = 9;
    } else {
      tipHash = "0x" + (10).toString(16).padStart(64, "0");
    }
    // A changed tip proves a fork even if the block read fails.
    blocksDown = state === "included";
    delayedStatus = "fails";
    // The poll that notices the fork requests the receipt before the next interval.
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    await waitFor(() => expect(node.statusReads).toBe(1));
    expect(stored()).toEqual(receipt);
    if (state === "included") {
      // A receipt arrives on the new tip before we can read its block. When the
      // original tip returns, the cached block already matches it.
      delayedAt = 4;
      delayedStatus = "included";
      await act(() => vi.advanceTimersByTimeAsync(5_000));
      expect(stored()).toMatchObject({ kind: "included", delayed: { state: "released", blockHeight: 10 } });
      tipHash = originalTip;
    }
    delayedStatus = "absent";
    const failedReads = node.statusReads;
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(stored()).toEqual({ kind: "absent", tipHash });
    // With a known common ancestor, the unaffected receipt in block 3 stays closed.
    expect(node.statusReads).toBe(failedReads + 1);

    chainTip += 1;
    tipHash = "0x" + chainTip.toString(16).padStart(64, "0");
    delayedAt = 4;
    delayedStatus = "included";
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(stored()).toMatchObject({ kind: "included", height: 4, delayed: { state: "released", blockHeight: chainTip } });
    // Once the release is final again, ordinary tip advances no longer trigger reads.
    chainTip += 1;
    tipHash = "0x" + chainTip.toString(16).padStart(64, "0");
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    expect(node.statusReads).toBe(failedReads + 2);
  });

  it("warns before guardian setup can replace a pooled transfer after an absent status", async () => {
    const prefix = `spq-demo-wallet:1:${"0x" + "11".repeat(32)}`;
    window.localStorage.setItem(`${prefix}:choice`, JSON.stringify({ kind: "funded", index: 503 }));
    const transfer = {
      kind: "transfer", hash: delayedHash, fromLabel: "Account 503", from: "0x" + (503).toString(16).padStart(64, "0"),
      nonce: 0, transfers: [{ to: "0x" + "12".repeat(32), amount: "1" }], amount: "1",
      gas: 60_000, maxFee: "120000", sentAt: 100, signingMs: 25,
      answer: { kind: "accepted", hash: delayedHash, where: "pool" },
    };
    window.localStorage.setItem(`${prefix}:sent`, JSON.stringify([transfer]));
    vi.stubGlobal("Worker", FundedKeysWorker);
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    delayedStatus = "absent";
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    const warning = await screen.findByText(/Submitting again may replace the earlier transaction/);
    expect(warning.classList.contains("warn")).toBe(true);
    expect(screen.getByRole("button", { name: "Set up guardian" })).toHaveProperty("disabled", false);
  });

  it("keeps Config closed while an account's guardian setup waits", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 503 }),
    );
    vi.stubGlobal("Worker", FundedKeysWorker);
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    delayParams = FULL_DELAY_PARAMS;
    render(<WalletApp />);
    const setupButton = (await screen.findByRole("button", { name: "Set up guardian" })) as HTMLButtonElement;
    await waitFor(() => expect(setupButton.disabled).toBe(false));
    expect((screen.getByRole("button", { name: "Config" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("names a funded watchtower in the change that waits before Config opens", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 502 }),
    );
    vi.stubGlobal("Worker", FundedKeysWorker);
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    const now = Math.floor(Date.now() / 1_000);
    pendingChange = {
      triplet_index: 0,
      proposed_config: { ...policy, watchers: ["0x" + (504).toString(16).padStart(64, "0")] },
      requested_at: String(now),
      own_due_at: String(now + 600),
      expected_activation_at: String(now + 600),
    };
    render(<WalletApp />);
    const note = await screen.findByText((_, element) => element?.tagName === "P" && /^Pending change/.test(element.textContent ?? ""));
    await waitFor(() => expect(note.textContent).toContain("Watchers · Account 504"));
  });

  it("drops a review of one account's change when another account becomes the active one", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 502 }),
    );
    vi.stubGlobal("Worker", FundedKeysWorker);
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    delayParams = FULL_DELAY_PARAMS;
    render(<WalletApp />);
    const configButton = async () => {
      const config = (await screen.findByRole("button", { name: "Config" })) as HTMLButtonElement;
      await waitFor(() => expect(config.disabled).toBe(false));
      return config;
    };
    // Both accounts read once, so neither is missing its state when the other becomes active.
    await configButton();
    fireEvent.change(screen.getByLabelText("Switch account"), { target: { value: "funded:504" } });
    await configButton();
    fireEvent.change(screen.getByLabelText("Switch account"), { target: { value: "funded:502" } });
    fireEvent.click(await configButton());
    fireEvent.change(await screen.findByLabelText(/Config delay/), { target: { value: "1" } });
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByRole("button", { name: "Confirm" });
    fireEvent.change(screen.getByLabelText("Switch account"), { target: { value: "funded:504" } });
    await waitFor(() => expect(screen.getByLabelText("Switch account")).toHaveProperty("value", "funded:504"));
    // The review was of account 502's change: account 504 gets a form of its own, never 502's Confirm.
    await waitFor(() => expect(screen.queryByRole("button", { name: "Confirm" })).toBeNull());
  });

  it("shows a followed watchtower's alert from the read that first shows the account follows it", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 502 }),
    );
    vi.stubGlobal("Worker", FundedKeysWorker);
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    const tower = "0x" + "77".repeat(32);
    delayParams = FULL_DELAY_PARAMS;
    followedTowers = [tower];
    const now = Math.floor(Date.now() / 1_000);
    alerts = { [tower]: { level: 3, level_set_at: String(now) } };
    render(<WalletApp />);
    await screen.findByText("250,000");
    // The tip has not moved: one read of the account, and the watchtower's with it.
    expect(await screen.findByText(/Level 3 · 2 h/)).toBeTruthy();
  });

  it("keeps showing a followed watchtower's alert when a read of it fails", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 502 }),
    );
    vi.stubGlobal("Worker", FundedKeysWorker);
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    const tower = "0x" + "77".repeat(32);
    delayParams = FULL_DELAY_PARAMS;
    followedTowers = [tower];
    const now = Math.floor(Date.now() / 1_000);
    alerts = { [tower]: { level: 3, level_set_at: String(now) } };
    render(<WalletApp />);
    // A poll reads the account, which names the watchtower; the poll of the next tip reads it.
    await screen.findByText("250,000");
    const nextTip = async (height: number) => {
      chainTip = height;
      tipHash = "0x" + height.toString(16).padStart(64, "0");
      await act(() => vi.advanceTimersByTimeAsync(5_000));
      await screen.findByRole("button", { name: new RegExp(`Block ${height}`) });
    };
    await nextTip(11);
    await screen.findByText(/Level 3 · 2 h/);
    failingAccounts = new Set([tower]);
    const reads = node.accountReads;
    await nextTip(12);
    await waitFor(() => expect(node.accountReads).toBeGreaterThan(reads));
    // A failed read is no news that the alert ended.
    expect(screen.getByText(/Level 3 · 2 h/)).toBeTruthy();
  });

  it("drops a review of one watchtower's alert when another account becomes the active one", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 502 }),
    );
    vi.stubGlobal("Worker", FundedKeysWorker);
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    const towerAt = (index: number) => "0x" + index.toString(16).padStart(64, "0");
    delayParams = FULL_DELAY_PARAMS;
    towers = new Set([towerAt(502), towerAt(504)]);
    render(<WalletApp />);
    const alertButton = async () => {
      const alert = (await screen.findByRole("button", { name: "Alert" })) as HTMLButtonElement;
      await waitFor(() => expect(alert.disabled).toBe(false));
      return alert;
    };
    // Both watchtowers read once, so neither is missing its state when the other becomes active.
    await alertButton();
    fireEvent.change(screen.getByLabelText("Switch account"), { target: { value: "funded:504" } });
    await alertButton();
    fireEvent.change(screen.getByLabelText("Switch account"), { target: { value: "funded:502" } });
    fireEvent.click(await alertButton());
    fireEvent.click(await screen.findByRole("button", { name: "Review" }));
    await screen.findByRole("button", { name: "Confirm" });
    fireEvent.change(screen.getByLabelText("Switch account"), { target: { value: "funded:504" } });
    await waitFor(() => expect(screen.getByLabelText("Switch account")).toHaveProperty("value", "funded:504"));
    // The review was of account 502's alert: account 504 gets a form of its own, never 502's Confirm.
    await waitFor(() => expect(screen.queryByRole("button", { name: "Confirm" })).toBeNull());
  });

  it("acts as a stored account of odd index, with account 0 as the guardian it co-signs with", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 503 }),
    );
    vi.stubGlobal("Worker", FundedKeysWorker);
    vi.stubGlobal("fetch", fakeNode().fetchImpl);
    render(<WalletApp />);

    await screen.findByText("Guardian: Account 0, which co-signs its transfers");
    expect(screen.getByLabelText("Switch account")).toHaveProperty("value", "funded:503");
  });

  it("names who sent a transfer that waited, from the block that includes it, once it is released", async () => {
    const account502 = "0x" + (502).toString(16).padStart(64, "0");
    window.localStorage.setItem(`spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`, JSON.stringify({ kind: "funded", index: 502 }));
    vi.stubGlobal("Worker", FundedKeysWorker);
    servesBlocks = true;
    delayedAt = 4;
    releaseRecipient = account502;
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);
    await screen.findByText("250,000");

    // Block 11 releases the transfer block 4 included: the account gains its 700.
    chainTip = 11;
    tipHash = "0x" + "23".repeat(32);
    accountBalance = "250700";
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    const row = await screen.findByText("Received from");
    const item = row.closest("li") as HTMLElement;
    await within(item).findByTitle(sender);
    expect(within(item).getByText(/^block 11 · /)).toBeDefined();
    fireEvent.click(within(item).getByRole("button", { name: "Show details" }));
    expect(within(item).getByText("Released in block")).toBeDefined();
    expect(within(item).getByRole("button", { name: /^4 · position 0/ })).toBeDefined();
    expect(within(item).queryByText(/may have been replaced/)).toBeNull();
  });

  for (const [status, readsAtNextTip, note] of [
    // A transaction the node says no block includes, as after a restart: given up after one read.
    ["absent", 1, "No transfer to this account was found in its block: it may have been replaced since."],
    // A failed read: asked again once per tip, not in a loop.
    ["fails", 2, "Reading the block for who sent it…"],
  ] as const) {
    it(`asks for a released transaction whose status read ${status === "fails" ? "fails" : "is not included"} at most once per tip`, async () => {
      const account502 = "0x" + (502).toString(16).padStart(64, "0");
      window.localStorage.setItem(`spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`, JSON.stringify({ kind: "funded", index: 502 }));
      vi.stubGlobal("Worker", FundedKeysWorker);
      servesBlocks = true;
      delayedAt = 4;
      delayedStatus = status;
      releaseRecipient = account502;
      const { node, fetchImpl } = fakeNode();
      node.accountsDown = false;
      vi.stubGlobal("fetch", fetchImpl);
      render(<WalletApp />);
      await screen.findByText("250,000");

      chainTip = 11;
      tipHash = "0x" + "23".repeat(32);
      accountBalance = "250700";
      await act(() => vi.advanceTimersByTimeAsync(5_000));
      await waitFor(() => expect(node.statusReads).toBe(1));
      // Polls at the same tip ask no more; this fixed wait shows that nothing more happens.
      await act(() => vi.advanceTimersByTimeAsync(15_000));
      expect(node.statusReads).toBe(1);
      const item = (await screen.findAllByText("+700")).map((element) => element.closest("li")).find(Boolean) as HTMLElement;
      expect(within(item).getByText("Received")).toBeDefined();
      fireEvent.click(within(item).getByRole("button", { name: "Show details" }));
      expect(within(item).getByText(note)).toBeDefined();

      chainTip = 12;
      tipHash = "0x" + "24".repeat(32);
      await act(() => vi.advanceTimersByTimeAsync(5_000));
      await waitFor(() => expect(node.statusReads).toBe(readsAtNextTip));
      // And no more after it; again a fixed wait to show nothing happens.
      await act(() => vi.advanceTimersByTimeAsync(15_000));
      expect(node.statusReads).toBe(readsAtNextTip);
    });
  }

  /** Account 502 of this browser, before block 11 releases `delayedHash` to it. */
  async function renderBeforeRelease() {
    window.localStorage.setItem(`spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`, JSON.stringify({ kind: "funded", index: 502 }));
    vi.stubGlobal("Worker", FundedKeysWorker);
    servesBlocks = true;
    delayedAt = 4;
    releaseRecipient = "0x" + (502).toString(16).padStart(64, "0");
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);
    await screen.findByText("250,000");
    return node;
  }

  function releaseAtBlock11() {
    chainTip = 11;
    tipHash = "0x" + "23".repeat(32);
    accountBalance = "250700";
  }

  it("follows at most RELEASED_LOOKUPS released transactions, newest change first", async () => {
    extraReleases = 60;
    const node = await renderBeforeRelease();
    releaseAtBlock11();
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    const item = (await screen.findAllByText("+700")).map((element) => element.closest("li")).find(Boolean) as HTMLElement;
    await within(item).findByText("Received from");
    // The first 50 of the 61, among them the one that paid this account; the rest given up.
    expect(node.statusReads).toBe(50);
    // At the next tip, the ones the node gave no height for are given up, not read again.
    chainTip = 12;
    tipHash = "0x" + "24".repeat(32);
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    expect(node.statusReads).toBe(50);
  });

  for (const [reported, enabled] of [
    [FULL_DELAY_PARAMS, true],
    [{ ...FULL_DELAY_PARAMS, max_config_change_tip: undefined }, false],
  ] as const) {
    it(`${enabled ? "opens" : "keeps closed"} Config based on the network tip caps`, async () => {
      delayParams = reported;
      await renderBeforeRelease();
      const config = (await screen.findByRole("button", { name: "Config" })) as HTMLButtonElement;
      await waitFor(() => expect(config.disabled).toBe(!enabled));
    });
  }

  it("keeps a sender it read when newer releases fill RELEASED_LOOKUPS", async () => {
    releaseHeight = 11;
    await renderBeforeRelease();
    releaseAtBlock11();
    // Each tip keeps its hash once a block follows it, so the wallet sees no reorganization.
    tipHash = "0x" + (11).toString(16).padStart(64, "0");
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    const item = () => (screen.getAllByText("+700").map((element) => element.closest("li")).find(Boolean) as HTMLElement);
    await waitFor(() => expect(within(item()).getByText("Received from")).toBeDefined());
    // A newer received change whose block lists 60 releases: the one of block 11 falls past the cap.
    crowdAt = 12;
    crowdReleases = 60;
    chainTip = 12;
    tipHash = "0x" + (12).toString(16).padStart(64, "0");
    accountBalance = "250800";
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    await screen.findAllByText("+100");
    // Polls after it; a fixed wait to show the sender stays.
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    expect(within(item()).getByText("Received from")).toBeDefined();
  });

  it("reads a wanted block the node does not have once per poll, not back to back", async () => {
    // Keep block 10 as block 11's parent. A fork would itself request another read.
    tipHash = "0x" + (10).toString(16).padStart(64, "0");
    // The block that includes the released transaction is not there to read.
    missingHeights = new Set([4]);
    const node = await renderBeforeRelease();
    releaseAtBlock11();
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    await waitFor(() => expect(node.statusReads).toBe(1));
    const readsBefore = node.blockReads;
    // Twelve polls at the same tip, 5 s apart; a fixed wait to show how many reads happen.
    await act(() => vi.advanceTimersByTimeAsync(60_000));
    // One read per poll, and one when the release's block was asked for: no read that stores
    // no block starts another.
    expect(node.blockReads - readsBefore).toBeLessThanOrEqual(13);
  });

  it("moves a watch entry added by index to the address its index derives now", async () => {
    const storeKey = `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:watched`;
    const derived504 = "0x" + (504).toString(16).padStart(64, "0");
    window.localStorage.setItem(
      storeKey,
      JSON.stringify([
        // Stored under an earlier derivation.
        { address: "0x" + "50".repeat(32), index: 504 },
        // Added by address: it stays.
        { address: watchedAddress, index: undefined },
      ]),
    );
    vi.stubGlobal("Worker", FundedKeysWorker);
    vi.stubGlobal("fetch", fakeNode().fetchImpl);
    render(<WalletApp />);

    await vi.waitFor(
      () =>
        expect(JSON.parse(window.localStorage.getItem(storeKey) ?? "[]")).toEqual([
          { address: derived504, index: 504 },
          { address: watchedAddress },
        ]),
      { timeout: 5_000 },
    );
  });

  it("keeps the stored account once the network read lands", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 504 }),
    );
    vi.stubGlobal("fetch", fakeNode().fetchImpl);
    render(<WalletApp />);

    expect(await screen.findByLabelText("Switch account")).toHaveProperty("value", "funded:504");
  });

  it("says why a funded account could not be watched, and keeps what was typed", async () => {
    vi.stubGlobal("Worker", BrokenWorker);
    vi.stubGlobal("fetch", fakeNode().fetchImpl);
    render(<WalletApp />);
    await screen.findByRole("button", { name: /Block 10/ });

    const input = screen.getByLabelText("Account to watch");
    fireEvent.change(input, { target: { value: "503" } });
    fireEvent.click(screen.getByRole("button", { name: "Watch" }));
    await screen.findByText("Could not derive account 503: the signer did not load: the wasm did not load");
    expect(input).toHaveProperty("value", "503");
  });

  it("opens the chain panel from the status strip, at the tip block", async () => {
    servesBlocks = true;
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    const strip = await screen.findByRole("button", { name: /Block 10/ });
    expect(strip).toHaveProperty("ariaExpanded", "false");
    // The strip draws the window's pace once the blocks are read.
    await screen.findByText("60.0 s blocks");
    fireEvent.click(strip);
    expect(strip).toHaveProperty("ariaExpanded", "true");

    const chain = screen.getByRole("region", { name: "Chain" });
    expect(within(chain).getByRole("button", { name: "Block 10, 1 transaction", pressed: true })).toBeDefined();
    expect(within(chain).getByText("Transactions in block")).toBeDefined();
    // One transaction in the window: singular wherever it is counted.
    expect(within(chain).getByText("Busiest: block 10, 1 transaction")).toBeDefined();
    // The block's value moved, and the one transaction's amount.
    expect(within(chain).getAllByText("2,500,000")).toHaveLength(2);
    expect(within(chain).getByRole("button", { name: "Copy sender address" })).toBeDefined();
    // Block 9 is one click back.
    fireEvent.click(within(chain).getByRole("button", { name: "Previous block" }));
    expect(within(chain).getByText("No transactions: a block with only its reward.")).toBeDefined();
  });

  it("leaves the accounts made in this browser out of Watching", async () => {
    const genesis = "0x" + "11".repeat(32);
    const mine = "0x" + "aa".repeat(32);
    window.localStorage.setItem(
      `spq-demo-wallet:1:${genesis}:own-accounts`,
      JSON.stringify([{ label: "My account 1", scheme: "SLH-BLAKE2s-128s", seed: "0x" + "09".repeat(48), address: mine, createdAt: 1 }]),
    );
    window.localStorage.setItem(
      `spq-demo-wallet:1:${genesis}:watched`,
      JSON.stringify([
        { address: mine, index: undefined },
        { address: watchedAddress, index: undefined },
      ]),
    );
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    const watching = await screen.findByRole("region", { name: "Watching" });
    await within(watching).findByText("1 account");
    expect(within(watching).getAllByRole("button", { name: /^Stop watching/ })).toHaveLength(1);
    expect(within(watching).getByTitle(watchedAddress)).toBeDefined();
    expect(within(watching).queryByTitle(mine)).toBeNull();
  });

  it("gives an account stored under a legacy address the address its seed gives now", async () => {
    // As a wallet of the earlier transaction format stored it, and chose it. The signer derives
    // the original key hash, "0xaa…", from the same seed.
    vi.stubGlobal("Worker", FundedKeysFailWorker);
    const genesis = "0x" + "11".repeat(32);
    const legacyAddress = "0x" + "0d".repeat(32);
    const keyAddress = "0x" + "aa".repeat(32);
    const stored = { label: "My account 1", scheme: "SLH-BLAKE2s-128s", seed: "0x" + "09".repeat(48), createdAt: 1 };
    window.localStorage.setItem(
      `spq-demo-wallet:1:${genesis}:own-accounts`,
      JSON.stringify([{ ...stored, address: legacyAddress }]),
    );
    window.localStorage.setItem(
      `spq-demo-wallet:1:${genesis}:choice`,
      JSON.stringify({ kind: "own", address: legacyAddress }),
    );
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    // The account is the active one, at its key hash, and is read there.
    await waitFor(() => expect(screen.getByLabelText("Switch account")).toHaveProperty("value", `own:${keyAddress}`));
    await screen.findByText("250,000");
    expect(screen.queryByText(/The signer failed/)).toBeNull();
    // Storage holds the account once, at the key hash, and the choice of it.
    expect(JSON.parse(window.localStorage.getItem(`spq-demo-wallet:1:${genesis}:own-accounts`) ?? "null")).toEqual([
      { ...stored, address: keyAddress },
    ]);
    expect(JSON.parse(window.localStorage.getItem(`spq-demo-wallet:1:${genesis}:choice`) ?? "null")).toEqual({
      kind: "own",
      address: keyAddress,
    });
  });

  it("warns when none of the node's transaction versions match the wallet's", async () => {
    txVersions = [2, 3];
    vi.stubGlobal("fetch", fakeNode().fetchImpl);
    render(<WalletApp />);
    await screen.findByText(/This node does not accept transaction version 1.*The wallet needs an update/);
  });

  it("shows no update notice when the node accepts the wallet's version among others", async () => {
    txVersions = [0, 1, 2];
    vi.stubGlobal("fetch", fakeNode().fetchImpl);
    render(<WalletApp />);
    await screen.findByRole("button", { name: /Block 10/ });
    expect(screen.queryByText(/The wallet needs an update/)).toBeNull();
  });

  it("shows a signer failure as the wallet's own, not as a node that does not answer", async () => {
    vi.stubGlobal("Worker", BrokenWorker);
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 504 }),
    );
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    await screen.findByText("The signer failed: the signer did not load: the wasm did not load");
    expect(screen.getByRole("button", { name: /Block 10/ })).toBeDefined();
    expect(screen.queryByText("No answer from the node")).toBeNull();
  });

  it("says when blocks cannot be read, though the node answers everything else", async () => {
    blocksDown = true;
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    await screen.findByText("Cannot read blocks: Failed to fetch");
    expect(screen.getByRole("button", { name: /Block 10/ })).toBeDefined();
    blocksDown = false;
    servesBlocks = true;
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(screen.queryByText("Cannot read blocks: Failed to fetch")).toBeNull();
  });

  it("clears a signer failure once the signer works again", async () => {
    vi.stubGlobal("Worker", FundedKeysFailWorker);
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:choice`,
      JSON.stringify({ kind: "funded", index: 504 }),
    );
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    await screen.findByText("The signer failed: no funded keys here");
    fireEvent.change(screen.getByLabelText("Switch account"), { target: { value: "new" } });
    await screen.findByText("My account 1");
    expect(screen.queryByText("The signer failed: no funded keys here")).toBeNull();
  });

  it("reads blocks one batch at a time, and reads a block picked during a read right after it", async () => {
    servesBlocks = true;
    blockReadMs = 50;
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    const strip = await screen.findByRole("button", { name: /Block 10/ });
    fireEvent.click(strip);
    const chain = screen.getByRole("region", { name: "Chain" });
    await within(chain).findByText("Transactions in block");
    // Back to block 1 while reads run: each pick asks for a read, as the poll does.
    for (let step = 0; step < 9; step++) fireEvent.click(within(chain).getByRole("button", { name: "Previous block" }));
    await within(chain).findByRole("heading", { name: "Block 1" });
    await within(chain).findByText("No transactions: a block with only its reward.");
    expect(node.mostBlockReadsInFlight).toBe(1);
  });

  it("reads a block picked below the window at once, not at the next poll", async () => {
    servesBlocks = true;
    chainTip = 25;
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    fireEvent.click(await screen.findByRole("button", { name: /Block 25/ }));
    const chain = screen.getByRole("region", { name: "Chain" });
    await within(chain).findByText("Transactions in block");
    // The window is blocks 6 to 25; block 5 is read only when picked. Time is not advanced to the
    // next poll (5 s), so only the read the pick starts can bring it.
    for (let step = 0; step < 20; step++) fireEvent.click(within(chain).getByRole("button", { name: "Previous block" }));
    await within(chain).findByRole("heading", { name: "Block 5" });
    await within(chain).findByText("No transactions: a block with only its reward.");
  });

  it("says it is connecting, not that the node is down, before the first answer", async () => {
    let releaseNetwork = () => {};
    const { node, fetchImpl } = fakeNode(new Promise<void>((resolve) => (releaseNetwork = resolve)));
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    expect(screen.getByRole("button", { name: "Connecting to the node…" })).toBeDefined();
    expect(screen.queryByText("No answer from the node")).toBeNull();
    releaseNetwork();
    await screen.findByRole("button", { name: /Block 10/ });
  });

  it("shows a block read that failed for each block as an error, not as blocks the chain lost", async () => {
    blockItemsFail = true;
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    await screen.findByText("Cannot read block 10: Internal error");
    expect(screen.getByRole("button", { name: /Block 10/ })).toBeDefined();
  });

  it("reads accounts without waiting for a slow block read", async () => {
    window.localStorage.setItem(
      `spq-demo-wallet:1:${"0x" + "11".repeat(32)}:watched`,
      JSON.stringify([{ address: watchedAddress, index: undefined }]),
    );
    servesBlocks = true;
    // Far longer than the wait below: only a poll that does not wait on it shows the balance.
    blockReadMs = 4_000;
    const { node, fetchImpl } = fakeNode();
    node.accountsDown = false;
    vi.stubGlobal("fetch", fetchImpl);
    render(<WalletApp />);

    await screen.findByText("250,000", {}, { timeout: 1_000 });
    expect(node.blockReadsInFlight).toBe(1);
  });
});
