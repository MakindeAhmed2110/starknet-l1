// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActiveAccount } from "@/lib/accounts";
import { type AccountState, NodeApi } from "@/lib/nodeApi";
import type { SentTransaction } from "@/lib/sentLog";
import type { SignedTransfer, TransferPreview } from "@/lib/signer/protocol";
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
};

/** One transfer to an account that has a record, from an account past its first transaction. */
const preview: TransferPreview = {
  bodyBytes: 136,
  declarationGas: null,
  gas: 53_176,
  leastGas: 53_176,
  maxGas: 73_176,
  totalAmount: "1",
  maxFee: "106352",
  feeAtBasePrice: "106352",
  burnedAtBasePrice: "53176",
  tipAtBasePrice: "53176",
  balanceAfter: "999787550",
};
const signed: SignedTransfer = {
  hash: "0x" + "cd".repeat(32),
  raw: "0x0a0b0c",
  bodyBytes: 136,
  transactionBytes: 8_027,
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
) {
  render(
    <SendSheet
      api={new NodeApi("https://node.test/v0", fetchImpl)}
      signer={signer as SignerClient}
      networkId={1}
      scheme={scheme}
      blockIntervalSecs={10}
      transferDelays={{ minSecs: 2, maxSecs: 172_800 }}
      numFundedAccounts={512}
      me={me}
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
    const previewTransfer = vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview);
    const signTransfer = vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ previewTransfer, signTransfer }, node());

    fillAndReview();
    fireEvent.click(await screen.findByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));

    // Priced for the sending account's own key, with no new recipient, at the balance read now.
    expect(previewTransfer.mock.calls[0]).toEqual([me.key, signTransfer.mock.calls[0]?.[1], [], "1", "999893903"]);
    expect(signTransfer.mock.calls[0]?.[0]).toEqual(me.key);
    expect(signTransfer.mock.calls[0]?.[1]).toEqual({
      network: 1,
      nonce: 2,
      price: "2",
      priority: "1",
      transfers: [{ recipient, amount: "1" }],
    });
    expect((onSent.mock.calls[0]?.[0] as SentTransaction).nonce).toBe(2);
  });

  it("says what declaring the account adds to the gas of its first transaction", async () => {
    // The signer's figures for a first payment of 1 at price 2, from the balance the node has now.
    const first: TransferPreview = {
      bodyBytes: 227,
      declarationGas: 5_232,
      gas: 58_408,
      leastGas: 58_408,
      maxGas: 98_408,
      totalAmount: "1",
      maxFee: "116816",
      feeAtBasePrice: "116816",
      burnedAtBasePrice: "58408",
      tipAtBasePrice: "58408",
      balanceAfter: "999777086",
    };
    renderSheet({ previewTransfer: vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(first) }, node());
    fillAndReview();
    await screen.findByText("58,408, 5,232 of it to declare this account, once");
  });

  it("says nothing of a declaration for a later transaction", async () => {
    renderSheet({ previewTransfer: vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview) }, node());
    fillAndReview();
    await screen.findByText("53,176");
    expect(screen.queryByText(/to declare this account/)).toBeNull();
  });

  it("does not sign while the account has a transaction in the pool", async () => {
    const signer: Partial<SignerClient> = {
      previewTransfer: vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview),
      signTransfer: vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed),
    };
    renderSheet(signer, node("0x" + "ee".repeat(32)));

    fillAndReview();
    await screen.findByText(
      "This account has a transaction in the pool. The pool holds one per account: send once it is in a block.",
    );
    expect(signer.previewTransfer).not.toHaveBeenCalled();
  });

  it("sends to several recipients in one transaction, counting a new account once", async () => {
    const account500 = "0x" + "0f94".repeat(16);
    const fresh = "0x" + "ee".repeat(32);
    const loadKey = vi.fn<SignerClient["loadKey"]>().mockResolvedValue({
      address: account500,
      publicKey: "0x00",
      scheme,
      loadMs: 0,
    });
    const previewTransfer = vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview);
    const signTransfer = vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed);
    const onSent = renderSheet({ loadKey, previewTransfer, signTransfer }, node(null, new Set([fresh])));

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
    expect(previewTransfer.mock.calls[0]?.[2]).toEqual([fresh]);
    expect(screen.getByText(/20,000 of it for a new account/)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(onSent).toHaveBeenCalledTimes(1));

    expect(signTransfer.mock.calls[0]?.[1].transfers).toEqual([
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
    const previewTransfer = vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview);
    renderSheet({ previewTransfer }, node());

    fireEvent.click(screen.getByRole("button", { name: "Paste a list" }));
    fireEvent.change(screen.getByLabelText("Transfers, one per line"), {
      target: { value: `${recipient}, 5\n${me.address}, 7` },
    });
    fireEvent.click(screen.getByRole("button", { name: "Use these" }));
    expect(screen.getByLabelText("To, transfer 2")).toHaveProperty("value", me.address);
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByText("Transfer 2: That is this account.");
    expect(previewTransfer).not.toHaveBeenCalled();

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
    const previewTransfer = vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(short);
    const signTransfer = vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed);
    const submitted: string[] = [];
    const onSent = renderSheet(
      { previewTransfer, signTransfer },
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
    const signTransfer = vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed);
    const submitted: string[] = [];
    const onSent = renderSheet(
      { previewTransfer: vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview), signTransfer },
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
    expect(signTransfer.mock.calls[0]?.[1]).toEqual({
      network: 1,
      nonce: 2,
      price: "2",
      priority: "1",
      transfers: [{ recipient, amount: "1" }],
    });
    expect(submitted).toEqual(["0x0a0b0d"]);
    expect((onSent.mock.calls[0]?.[0] as SentTransaction).fault).toBe("Broken signature");
  });

  it("signs a fault in the body, at the nonce and balance the node has now", async () => {
    const previewTransfer = vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(short);
    const signTransfer = vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed);
    renderSheet(
      { previewTransfer, signTransfer },
      node(null, new Set(), { error: { code: 7, message: "BALANCE_NOT_COVERED", data: null } }),
      vi.fn(),
      true,
    );

    fireEvent.click(screen.getByLabelText(/Amount above the balance/));
    fillAndReview();
    await screen.findByRole("button", { name: "Send unchecked" });
    // The balance read now, 999,893,903, plus 1; not the polled 1,000,000,000.
    const faulted = { network: 1, nonce: 2, price: "2", priority: "1", transfers: [{ recipient, amount: "999893904" }] };
    expect(previewTransfer.mock.calls[0]?.[1]).toEqual(faulted);
    expect(screen.getByText("999,893,904")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Send unchecked" }));
    await screen.findByText("As expected");
    expect(signTransfer.mock.calls[0]?.[1]).toEqual(faulted);
  });

  it("replaces a pool transaction without outbidding it, which the checks would stop", async () => {
    const poolTx = "0x" + "ee".repeat(32);
    const signTransfer = vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed);
    renderSheet(
      { previewTransfer: vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview), signTransfer },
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
    expect(signTransfer.mock.calls[0]?.[1]).toMatchObject({ nonce: 2, price: "0", priority: "0" });
  });

  it("expects the node to take a transfer it already holds, the same body as the pool transaction", async () => {
    // The pool transaction is this very transfer: the same body, so the same hash.
    const poolTx = signed.hash;
    renderSheet(
      {
        previewTransfer: vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview),
        signTransfer: vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed),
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
        previewTransfer: vi.fn<SignerClient["previewTransfer"]>().mockResolvedValue(preview),
        signTransfer: vi.fn<SignerClient["signTransfer"]>().mockResolvedValue(signed),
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
