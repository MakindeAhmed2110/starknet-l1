// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActiveAccount } from "@/lib/accounts";
import { type AccountState, NodeApi } from "@/lib/nodeApi";
import type { SentTransaction } from "@/lib/sentLog";
import { type SignedTransfer, type TransferPreview, paymentAction } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

import { SendSheet } from "./SendSheet";

afterEach(cleanup);

const scheme = "SLH-BLAKE2s-128s";
const me: ActiveAccount = {
  label: "My account 1",
  badge: "M1",
  address: "0x" + "aa".repeat(32),
  key: { kind: "seed", scheme, seed: "0x" + "09".repeat(48) },
};
const recipient = "0x" + "bb".repeat(32);
/** The account as the last poll read it: before its transfer at nonce 1 reached a block. */
const polled: AccountState = {
  address: me.address,
  exists: true,
  balance: "1000000000",
  nonce: 1,
  poolTx: undefined,
  tipHeight: 118,
  tipHash: undefined,
  config: undefined,
};

/** One transfer to an account that has a record, from an account past its first transaction. */
const preview: TransferPreview = {
  waits: false,
  bodyBytes: 133,
  gas: 53_128,
  leastGas: 53_128,
  maxGas: 93_128,
  totalAmount: "1",
  maxFee: "106256",
  feeAtBasePrice: "106256",
  burnedAtBasePrice: "53128",
  tipAtBasePrice: "53128",
  balanceAfter: "999893743",
};
const signed: SignedTransfer = {
  hash: "0x" + "cd".repeat(32),
  raw: "0x0a0b0c",
  bodyBytes: 133,
  transactionBytes: 8_023,
  signingMs: 260,
};

/**
 * A node at height 119, where `me` is at nonce 2, with `myPoolTx` in its pool; the addresses in
 * `newAccounts` have no record yet.
 */
function node(
  myPoolTx: string | null = null,
  newAccounts: ReadonlySet<string> = new Set(),
  submit: { error?: { code: number; message: string; data?: unknown }; submitted?: string[] } = {},
): typeof fetch {
  return (async (_url: string | URL | Request, init?: RequestInit) => {
    const calls = JSON.parse(String(init?.body)) as {
      id: number;
      method: string;
      params?: { address?: string; transaction?: string; hash?: string };
    }[];
    const answers = calls.map((call) => {
      if (call.method === "spq_getTransactionStatus") {
        const held = call.params?.hash === myPoolTx;
        return { jsonrpc: "2.0", id: call.id, result: { tip: { hash: "0x" + "22".repeat(32), height: 119 }, status: held ? "pool" : "unknown" } };
      }
      if (call.method === "spq_submitTransaction") {
        submit.submitted?.push(String(call.params?.transaction));
        return submit.error === undefined
          ? { jsonrpc: "2.0", id: call.id, result: { hash: signed.hash, status: "pool" } }
          : { jsonrpc: "2.0", id: call.id, error: submit.error };
      }
      return {
        jsonrpc: "2.0",
        id: call.id,
        result:
          call.params?.address === me.address
            ? { tip: { hash: "0x" + "22".repeat(32), height: 119 }, exists: true, balance: "999893903", nonce: 2, pool_tx: myPoolTx }
            : newAccounts.has(String(call.params?.address))
              ? { tip: { hash: "0x" + "22".repeat(32), height: 119 }, exists: false, balance: "0", nonce: 0, pool_tx: null }
              : { tip: { hash: "0x" + "22".repeat(32), height: 119 }, exists: true, balance: "5", nonce: 0, pool_tx: null },
      };
    });
    return new Response(JSON.stringify(answers), { status: 200 });
  }) as typeof fetch;
}

function renderSheet(
  signer: Partial<SignerClient>,
  fetchImpl: typeof fetch,
  onSent = vi.fn(),
  checksOff = false,
  myAccount: AccountState = polled,
  account: ActiveAccount = me,
) {
  render(
    <SendSheet
      api={new NodeApi("https://node.test/v0", fetchImpl)}
      signer={signer as SignerClient}
      networkId={1}
      scheme={scheme}
      schemes={[scheme]}
      blockIntervalSecs={10}
      transferDelays={{ minSecs: 2, maxSecs: 172_800 }}
      numFundedAccounts={512}
      me={account}
      myAccount={myAccount}
      nextBasePrice="1"
      blockedReason={undefined}
      checksOff={checksOff}
      onClose={() => {}}
      onSent={onSent}
    />,
  );
  return onSent;
}

function fillAndReview() {
  fireEvent.change(screen.getByLabelText("To"), { target: { value: recipient } });
  fireEvent.change(screen.getByLabelText("Amount"), { target: { value: "1" } });
  fireEvent.click(screen.getByRole("button", { name: "Review" }));
}

describe("SendSheet", () => {
  it("signs at the nonce and balance the node has now, not at the last poll's", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ previewAction, signAction }, node());

    fillAndReview();
    fireEvent.click(await screen.findByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));

    // Priced for the sending account's own key, with no new recipient, at the balance read now.
    expect(previewAction.mock.calls[0]).toEqual([
      me.key,
      signAction.mock.calls[0]?.[1],
      { definition: undefined, guardianDefinition: undefined, newRecipients: [], basePrice: "1", balance: "999893903" },
    ]);
    expect(signAction.mock.calls[0]?.[0]).toEqual(me.key);
    expect(signAction.mock.calls[0]?.[1]).toEqual(
      paymentAction({
        network: 1,
        nonce: 2,
        price: "2",
        priority: "1",
        transfers: [{ recipient, amount: "1" }],
      }),
    );
    // The metadata field was left empty: the body carries none.
    expect(signAction.mock.calls[0]?.[1]).not.toHaveProperty("metadata");
    expect((onSent.mock.calls[0]?.[0] as SentTransaction).nonce).toBe(2);
  });

  it("shows the gas of the payment", async () => {
    renderSheet({ previewAction: vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview) }, node());
    fillAndReview();
    await screen.findByText("53,128");
  });

  it("prices and signs the metadata typed, in lower case, and shows it in the review", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ previewAction, signAction }, node());
    const metadata = "0x" + "4a".repeat(32);

    fireEvent.change(screen.getByLabelText("Metadata, optional"), { target: { value: ` 0x${"4A".repeat(32)} ` } });
    fillAndReview();
    await screen.findByText(metadata);
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));

    const withMetadata = paymentAction({
      network: 1,
      nonce: 2,
      price: "2",
      priority: "1",
      transfers: [{ recipient, amount: "1" }],
      metadata,
    });
    expect(withMetadata.metadata).toBe(metadata);
    expect(previewAction.mock.calls[0]?.[1]).toEqual(withMetadata);
    expect(signAction.mock.calls[0]?.[1]).toEqual(withMetadata);
  });

  it("refuses metadata that is not 32 bytes of hex before it asks the node or the signer", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const fetchImpl = vi.fn(node());
    renderSheet({ previewAction }, fetchImpl);

    fireEvent.change(screen.getByLabelText("Metadata, optional"), { target: { value: "0x" + "4a".repeat(31) } });
    fillAndReview();
    await screen.findByText("Metadata is 0x and 64 hex digits, or left empty for none.");
    expect(fetchImpl).not.toHaveBeenCalled();
    expect(previewAction).not.toHaveBeenCalled();
    // Still on the form, with what was typed.
    expect(screen.getByLabelText("Metadata, optional")).toHaveProperty("value", "0x" + "4a".repeat(31));
  });

  it("keeps the metadata typed across the review and back", async () => {
    renderSheet({ previewAction: vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview) }, node());
    const metadata = "0x" + "4a".repeat(32);

    fireEvent.change(screen.getByLabelText("Metadata, optional"), { target: { value: metadata } });
    fillAndReview();
    fireEvent.click(await screen.findByRole("button", { name: "Back" }));
    expect(screen.getByLabelText("Metadata, optional")).toHaveProperty("value", metadata);
  });

  it("does not sign while the account has a transaction in the pool", async () => {
    const signer: Partial<SignerClient> = {
      previewAction: vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview),
      signAction: vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed),
    };
    renderSheet(signer, node("0x" + "ee".repeat(32)));

    fillAndReview();
    await screen.findByText(
      "This account has a transaction in the pool. The pool holds one per account: send once it is in a block.",
    );
    expect(signer.previewAction).not.toHaveBeenCalled();
  });

  it("sends to several recipients in one transaction, counting a new account once", async () => {
    const account500 = "0x" + "0f94".repeat(16);
    const fresh = "0x" + "ee".repeat(32);
    const loadKey = vi.fn<SignerClient["loadKey"]>().mockResolvedValue({
      address: account500,
      publicKey: "0x00",
      scheme,
      guardian: null,
      setup: null,
      loadMs: 0,
    });
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ loadKey, previewAction, signAction }, node(null, new Set([fresh])));

    fireEvent.change(screen.getByLabelText("To"), { target: { value: "500" } });
    fireEvent.change(screen.getByLabelText("Amount"), { target: { value: "1,000" } });
    fireEvent.click(screen.getByRole("button", { name: "Add recipient" }));
    fireEvent.change(screen.getByLabelText("To, transfer 2"), { target: { value: fresh } });
    fireEvent.change(screen.getByLabelText("Amount, transfer 2"), { target: { value: "20" } });
    fireEvent.click(screen.getByRole("button", { name: "Add recipient" }));
    fireEvent.change(screen.getByLabelText("To, transfer 3"), { target: { value: fresh } });
    fireEvent.change(screen.getByLabelText("Amount, transfer 3"), { target: { value: "3" } });
    expect(screen.getByText(/3 transfers, 1,023 in all/)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Review" }));

    await screen.findByText(/appears more than once\. The chain allows it/);
    expect(screen.getByText("1,023")).toBeDefined();
    // One new account though it is paid twice.
    expect(previewAction.mock.calls[0]?.[2].newRecipients).toEqual([fresh]);
    expect(screen.getByText(/20,000 of it for a new account/)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));

    expect(signAction.mock.calls[0]?.[1].action).toMatchObject({ kind: "transfers" });
    expect((signAction.mock.calls[0]?.[1].action as { transfers: unknown }).transfers).toEqual([
      { recipient: account500, amount: "1000" },
      { recipient: fresh, amount: "20" },
      { recipient: fresh, amount: "3" },
    ]);
    const entry = onSent.mock.calls[0]?.[0] as SentTransaction;
    expect(entry.transfers).toEqual([
      { to: account500, amount: "1000" },
      { to: fresh, amount: "20" },
      { to: fresh, amount: "3" },
    ]);
    expect(entry.amount).toBe("1023");
  });

  it("takes a pasted list as rows, and names the row that is wrong", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    renderSheet({ previewAction }, node());

    fireEvent.click(screen.getByRole("button", { name: "Paste a list" }));
    fireEvent.change(screen.getByLabelText("Transfers, one per line"), {
      target: { value: `${recipient}, 5\n${me.address}, 7` },
    });
    fireEvent.click(screen.getByRole("button", { name: "Use these" }));
    expect(screen.getByLabelText("To, transfer 2")).toHaveProperty("value", me.address);
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Transfer 2: That is this account.");
    expect(previewAction).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Remove transfer 2" }));
    fireEvent.click(screen.getByRole("button", { name: "Paste a list" }));
    fireEvent.change(screen.getByLabelText("Transfers, one per line"), { target: { value: "500" } });
    fireEvent.click(screen.getByRole("button", { name: "Use these" }));
    expect(screen.getByText('Line 1 is not a recipient and an amount: "500".')).toBeDefined();
  });

  it("stops adding rows at the most a transaction holds", () => {
    renderSheet({}, node());
    const add = screen.getByRole("button", { name: "Add recipient" });
    for (let row = 1; row < 16; row++) fireEvent.click(add);
    expect(screen.getByLabelText("To, transfer 16")).toBeDefined();
    expect(add).toHaveProperty("disabled", true);
  });

  it("shows no faults while the checks are on", () => {
    renderSheet({}, node());
    expect(screen.queryByRole("group", { name: "Break it" })).toBeNull();
  });
});

describe("SendSheet with the checks off", () => {
  const short: TransferPreview = { ...preview, balanceAfter: null };

  it("sends a transfer the balance does not cover, and shows the node refused it as its rules say", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(short);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const submitted: string[] = [];
    const onSent = renderSheet(
      { previewAction, signAction },
      node(null, new Set(), { error: { code: 7, message: "BALANCE_NOT_COVERED", data: null }, submitted }),
      vi.fn(),
      true,
    );

    fillAndReview();
    await screen.findByText("Refused: the balance does not cover the amounts and the fee.");
    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));

    await screen.findByText("As expected");
    expect(submitted).toEqual([signed.raw]);
    expect(screen.getByText("BALANCE_NOT_COVERED")).toBeDefined();
    const entry = onSent.mock.calls[0]?.[0] as SentTransaction;
    expect(entry.answer).toMatchObject({ kind: "refused", code: "BALANCE_NOT_COVERED" });
    expect(entry.fault).toBeUndefined();
  });

  it("puts the picked fault in the bytes it submits, and records it", async () => {
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const submitted: string[] = [];
    const onSent = renderSheet(
      { previewAction: vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview), signAction },
      node(null, new Set(), { error: { code: 2, message: "INVALID_SIGNATURE", data: null }, submitted }),
      vi.fn(),
      true,
    );

    fireEvent.click(screen.getByLabelText(/Broken signature/));
    fillAndReview();
    await screen.findByText("Refused: the signature does not verify.");
    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));

    await screen.findByText("As expected");
    // The signer signed the transfer as built; the last bit of its signature, the encoding's last
    // byte (here 0x0c), went out flipped.
    expect(signAction.mock.calls[0]?.[1]).toEqual(
      paymentAction({
        network: 1,
        nonce: 2,
        price: "2",
        priority: "1",
        transfers: [{ recipient, amount: "1" }],
      }),
    );
    expect(submitted).toEqual(["0x0a0b0d"]);
    expect((onSent.mock.calls[0]?.[0] as SentTransaction).fault).toBe("Broken signature");
  });

  it("signs a fault in the body, at the nonce and balance the node has now", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(short);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    renderSheet(
      { previewAction, signAction },
      node(null, new Set(), { error: { code: 7, message: "BALANCE_NOT_COVERED", data: null } }),
      vi.fn(),
      true,
    );

    fireEvent.click(screen.getByLabelText(/Amount above the balance/));
    fillAndReview();
    await screen.findByRole("button", { name: "Send unchecked" });
    // The balance read now, 999,893,903, plus 1; not the polled 1,000,000,000.
    const faulted = { network: 1, nonce: 2, price: "2", priority: "1", transfers: [{ recipient, amount: "999893904" }] };
    expect(previewAction.mock.calls[0]?.[1]).toEqual(paymentAction(faulted));
    expect(screen.getByText("999,893,904")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));
    await screen.findByText("As expected");
    expect(signAction.mock.calls[0]?.[1]).toEqual(paymentAction(faulted));
  });

  it("leaves the metadata in a body it puts a fault in", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(short);
    renderSheet(
      { previewAction },
      node(null, new Set(), { error: { code: 7, message: "BALANCE_NOT_COVERED", data: null } }),
      vi.fn(),
      true,
    );
    const metadata = "0x" + "4a".repeat(32);

    fireEvent.click(screen.getByLabelText(/Amount above the balance/));
    fireEvent.change(screen.getByLabelText("Metadata, optional"), { target: { value: metadata } });
    fillAndReview();
    await screen.findByRole("button", { name: "Send unchecked" });
    expect(previewAction.mock.calls[0]?.[1]).toEqual(
      paymentAction({
        network: 1,
        nonce: 2,
        price: "2",
        priority: "1",
        transfers: [{ recipient, amount: "999893904" }],
        metadata,
      }),
    );
    expect(previewAction.mock.calls[0]?.[1].metadata).toBe(metadata);
  });

  it("replaces a pool transaction without outbidding it, which the checks would stop", async () => {
    const poolTx = "0x" + "ee".repeat(32);
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    renderSheet(
      { previewAction: vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview), signAction },
      node(poolTx, new Set(), { error: { code: 9, message: "MARGIN_NOT_MET", data: { pool_tx: poolTx } } }),
      vi.fn(),
      true,
      { ...polled, nonce: 2, poolTx },
    );

    fireEvent.click(screen.getByLabelText(/Replace without outbidding/));
    fillAndReview();
    await screen.findByText(
      "This account has a transaction in the pool. The pool holds one per account: send once it is in a block.",
    );
    expect(screen.getByText("Refused: it does not outbid the account's pool transaction.")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));

    await screen.findByText("As expected");
    expect(signAction.mock.calls[0]?.[1]).toMatchObject({ nonce: 2, price: "0", priority: "0" });
  });

  it("expects the node to take a transfer it already holds, the same body as the pool transaction", async () => {
    // The pool transaction is this very transfer: the same body, so the same hash.
    const poolTx = signed.hash;
    renderSheet(
      {
        previewAction: vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview),
        signAction: vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed),
      },
      node(poolTx),
      vi.fn(),
      true,
      { ...polled, nonce: 2, poolTx },
    );

    fireEvent.click(screen.getByLabelText(/Replace without outbidding/));
    fillAndReview();
    fireEvent.click(await screen.findByRole("button", { name: "Send unchecked" }));

    await screen.findByText("As expected");
    expect(
      screen.getByText("Accepted: the node already holds this very transaction in its pool (the same body, so the same hash)."),
    ).toBeDefined();
  });

  it("does not offer a replacement for an open transfer the node no longer holds in its pool", () => {
    // The wallet's last transfer is open (its answer was lost), but the node reports no pool
    // transaction: the review would refuse the fault, so the picker does too.
    render(
      <SendSheet
        api={new NodeApi("https://node.test/v0", node())}
        signer={{} as SignerClient}
        networkId={1}
        scheme={scheme}
        schemes={[scheme]}
        blockIntervalSecs={10}
        transferDelays={{ minSecs: 2, maxSecs: 172_800 }}
        numFundedAccounts={512}
        me={me}
        myAccount={polled}
        nextBasePrice="1"
        blockedReason="Your last transfer is still waiting for a block."
        checksOff
        onClose={() => {}}
        onSent={() => {}}
      />,
    );
    expect((screen.getByLabelText(/Replace without outbidding/) as HTMLInputElement).disabled).toBe(true);
  });

  it("offers a fault only where it can apply", () => {
    renderSheet({}, node(), vi.fn(), true, { ...polled, nonce: 0 });
    const radio = (name: RegExp) => screen.getByLabelText(name) as HTMLInputElement;
    expect(radio(/Spent nonce/).disabled).toBe(true);
    expect(screen.getByText("The account has sent nothing yet, so it has no spent nonce.")).toBeDefined();
    expect(radio(/Replace without outbidding/).disabled).toBe(true);
    expect(radio(/Nonce ahead/).disabled).toBe(false);
    expect(radio(/No fault/).checked).toBe(true);
  });

  it("says when the node answers otherwise than its rules", async () => {
    // A spent nonce the node took: the rules say NONCE_EXPIRED.
    renderSheet(
      {
        previewAction: vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview),
        signAction: vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed),
      },
      node(),
      vi.fn(),
      true,
    );

    fireEvent.click(screen.getByLabelText(/Spent nonce/));
    fillAndReview();
    fireEvent.click(await screen.findByRole("button", { name: "Send unchecked" }));

    await screen.findByText("Not what the rules say");
    expect(screen.getByText("accepted, in the pool")).toBeDefined();
  });
});

describe("SendSheet on an account with a guardian", () => {
  const guardianAddress = "0x" + "00".repeat(32);
  const delays = { minTransferDelaySecs: 2, maxTransferDelaySecs: 172_800 };
  const guardianKey = { kind: "funded", network: 1, schemes: [scheme], index: 0, blockIntervalSecs: 10, ...delays } as const;
  const guarded: ActiveAccount = {
    label: "Account 501",
    badge: "501",
    address: "0x" + "01f5".repeat(16),
    key: { kind: "funded", network: 1, schemes: [scheme], index: 501, blockIntervalSecs: 10, ...delays },
    guardian: { address: guardianAddress, label: "Account 0", key: guardianKey },
  };
  const definition = (keyHash: string, transferDelay: number, guardian: string | null) => ({
    key_hashes: [keyHash],
    threshold: 1,
    transfer_delay_seconds: transferDelay,
    owner_delay_seconds: transferDelay,
    recovery_delay_seconds: null,
    watchtowers: [],
    guardian,
  });
  const configOf = (inForce: object) => ({
    timestamp: 1,
    stored: inForce,
    in_force: inForce,
    cancel_count: 0,
    pending_change: null,
    transfers_blocked: false,
  });
  const tip = { hash: "0x" + "22".repeat(32), height: 119 };

  /** A node where the guarded account waits 180 s, and its guardian has a config unless `missingConfig`. */
  function guardedNode(missingConfig = false, submit: { error?: { code: number; message: string; data?: unknown } } = {}) {
    return (async (_url: string | URL | Request, init?: RequestInit) => {
      const calls = JSON.parse(String(init?.body)) as { id: number; method: string; params?: { address?: string } }[];
      const answers = calls.map((call) => {
        if (call.method === "spq_getTransactionStatus") {
          return { jsonrpc: "2.0", id: call.id, result: { tip, status: "unknown" } };
        }
        if (call.method === "spq_submitTransaction") {
          return submit.error === undefined
            ? { jsonrpc: "2.0", id: call.id, result: { hash: signed.hash, status: "pool" } }
            : { jsonrpc: "2.0", id: call.id, error: submit.error };
        }
        const address = call.params?.address;
        const result =
          address === guarded.address
            ? { tip, exists: true, balance: "1000000", nonce: 4, pool_tx: null, config: configOf(definition("0x" + "aa".repeat(32), 180, guardianAddress)) }
            : address === guardianAddress
              ? { tip, exists: true, balance: "5", nonce: 9, pool_tx: null, config: missingConfig ? null : configOf(definition("0x" + "cc".repeat(32), 0, null)) }
              : { tip, exists: true, balance: "5", nonce: 0, pool_tx: null, config: null };
        return { jsonrpc: "2.0", id: call.id, result };
      });
      return new Response(JSON.stringify(answers), { status: 200 });
    }) as typeof fetch;
  }

  it("co-signs with the guardian's key, priced with its definition, and says the transfer waits", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue({ ...preview, waits: true });
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ previewAction, signAction }, guardedNode(), vi.fn(), false, polled, guarded);

    fillAndReview();
    await screen.findByText(/This transfer waits out its transfer delay, 3 min, and a block then pays it\./);
    expect(screen.getByText(/co-signed by its guardian, Account 0/)).toBeDefined();
    const [, request, context] = previewAction.mock.calls[0] ?? [];
    expect(request?.signerSet).toBe("both");
    expect(context?.definition?.transferDelaySeconds).toBe(180);
    expect(context?.guardianDefinition?.keyHashes).toEqual(["0x" + "cc".repeat(32)]);

    fireEvent.click(screen.getByRole("button", { name: "Sign with both keys" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));
    expect(signAction.mock.calls[0]?.[0]).toEqual(guarded.key);
    expect(signAction.mock.calls[0]?.[1].signerSet).toBe("both");
    expect(signAction.mock.calls[0]?.[2]).toEqual(guardianKey);
    const entry = onSent.mock.calls[0]?.[0] as SentTransaction;
    expect(entry).toMatchObject({ waits: true, coSignedBy: "Account 0", nonce: 4 });
  });

  it("does not sign when the node omits the guardian config", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    renderSheet({ previewAction }, guardedNode(true), vi.fn(), false, polled, guarded);

    fillAndReview();
    await screen.findByText(
      "The node did not return a config for Account 0.",
    );
    expect(previewAction).not.toHaveBeenCalled();
  });

  it("signs as the owner alone with the fault on, and expects the node to refuse the signer set", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue({ ...preview, waits: true });
    const signAction = vi.fn<SignerClient["signAction"]>().mockResolvedValue(signed);
    const error = { code: 34, message: "SIGNER_SET_NOT_ALLOWED", data: { signer_set: "owner" } };
    const onSent = renderSheet({ previewAction, signAction }, guardedNode(false, { error }), vi.fn(), true, polled, guarded);

    fireEvent.click(screen.getByLabelText(/Without the guardian/));
    fillAndReview();
    await screen.findByText("Refused: on an account with a guardian, the owner and the guardian sign a transfer together.");
    expect(previewAction.mock.calls[0]?.[2].guardianDefinition).toBeUndefined();
    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));
    await screen.findByText("As expected");
    expect(signAction.mock.calls[0]?.[1].signerSet).toBe("owner");
    expect(signAction.mock.calls[0]?.[2]).toBeUndefined();
    expect((onSent.mock.calls[0]?.[0] as SentTransaction).coSignedBy).toBeUndefined();
  });
});

describe("SendSheet on an account that follows a watchtower", () => {
  const TOWER = "0x" + "0b".repeat(32);
  const tip = { hash: "0x" + "22".repeat(32), height: 119 };
  const params = {
    maxOwnerDelaySecs: 172_800,
    maxRecoveryDelaySecs: 604_800,
    timeGridSecs: 60,
    alertDelaysSecs: [300, 600, 1_200],
    watchtowers: [TOWER],
    maxConfigChangeTip: "10",
    maxAlertTip: "10",
  };
  const inForce = {
    key_hashes: ["0x" + "aa".repeat(32)],
    threshold: 1,
    transfer_delay_seconds: 0,
    owner_delay_seconds: 0,
    recovery_delay_seconds: null,
    watchtowers: [TOWER],
    guardian: null,
  };

  /** A node at timestamp 1,050 where `me` follows the watchtower, whose last alert is `alert`. */
  function followerNode(alert: unknown, transferDelaySeconds = 0) {
    const followerInForce = { ...inForce, transfer_delay_seconds: transferDelaySeconds };
    return (async (_url: string | URL | Request, init?: RequestInit) => {
      const calls = JSON.parse(String(init?.body)) as { id: number; method: string; params?: { address?: string } }[];
      const answers = calls.map((call) => {
        const address = call.params?.address;
        const result =
          address === me.address
            ? {
                tip,
                exists: true,
                balance: "1000000",
                nonce: 2,
                pool_tx: null,
                config: {
                  timestamp: 1_050,
                  stored: followerInForce,
                  in_force: followerInForce,
                  cancel_count: 0,
                  pending_change: null,
                  transfers_blocked: false,
                },
              }
            : address === TOWER
              ? { tip, exists: true, balance: "5", nonce: 3, pool_tx: null, config: null, alert }
              : { tip, exists: true, balance: "5", nonce: 0, pool_tx: null, config: null };
        return { jsonrpc: "2.0", id: call.id, result };
      });
      return new Response(JSON.stringify(answers), { status: 200 });
    }) as typeof fetch;
  }

  function renderFollower(previewAction: SignerClient["previewAction"], alert: unknown, transferDelaySeconds = 0) {
    render(
      <SendSheet
        api={new NodeApi("https://node.test/v0", followerNode(alert, transferDelaySeconds))}
        signer={{ previewAction } as SignerClient}
        networkId={1}
        scheme={scheme}
        schemes={[scheme]}
        blockIntervalSecs={10}
        transferDelays={{ minSecs: 180, maxSecs: 172_800 }}
        delayParams={params}
        numFundedAccounts={512}
        me={me}
        myAccount={polled}
        nextBasePrice="1"
        blockedReason={undefined}
        checksOff={false}
        onClose={() => {}}
        onSent={() => {}}
      />,
    );
  }

  it("prices the transfer as waiting while the watchtower's alert is active, and says for how long at least", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue({ ...preview, waits: true });
    // Level 2, until 1,620: active at 1,050.
    renderFollower(previewAction, { level: 2, raised_at: 1_000, expires_at: 1_620 });
    fillAndReview();
    await screen.findByText(/This transfer waits out at least 10 min: a watchtower this account follows raised an alert/);
    expect(previewAction.mock.calls[0]?.[2]?.waits).toBe(true);
  });

  it("names the transfer delay, not the alert, when the delay is the longer wait", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue({ ...preview, waits: true });
    // Level 2's step is 10 min; the account's transfer delay is 60 min.
    renderFollower(previewAction, { level: 2, raised_at: 1_000, expires_at: 1_620 }, 3_600);
    fillAndReview();
    await screen.findByText(/This transfer waits out its transfer delay, 60 min,/);
    expect(screen.queryByText(/raised an alert/)).toBeNull();
  });

  it("leaves the signer to read the definition once the alert expired", async () => {
    const previewAction = vi.fn<SignerClient["previewAction"]>().mockResolvedValue(preview);
    renderFollower(previewAction, { level: 2, raised_at: 0, expires_at: 660 });
    fillAndReview();
    await screen.findByText(/This transfer is paid in the next block/);
    expect(previewAction.mock.calls[0]?.[2]).not.toHaveProperty("waits");
  });
});
