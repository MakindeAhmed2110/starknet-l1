import { describe, expect, it } from "vitest";

import { MAX_AMOUNT } from "./amounts";
import {
  type FaultContext,
  type FaultId,
  answerMatches,
  applyFault,
  expectAnswer,
  expectHeld,
  faultUnavailable,
  POOL_TAKEN,
  poolStop,
  tamperRaw,
} from "./faults";
import type { TransferRequest } from "./signer/protocol";

const recipient = "0x" + "bb".repeat(32);
const other = "0x" + "cc".repeat(32);
const request: TransferRequest = {
  network: 1,
  nonce: 4,
  price: "2",
  priority: "1",
  transfers: [
    { recipient, amount: "10" },
    { recipient: other, amount: "5" },
  ],
};
const context: FaultContext = {
  nonce: 4,
  balance: "1000",
  nextBasePrice: "1",
  hasPoolTx: false,
  hasGuardian: false,
  transfersBlocked: false,
};

describe("applyFault", () => {
  it("changes only what the fault names", () => {
    expect(applyFault("none", request, context)).toEqual(request);
    expect(applyFault("amountAboveBalance", request, context).transfers).toEqual([
      { recipient, amount: "1001" },
      { recipient: other, amount: "5" },
    ]);
    expect(applyFault("zeroAmount", request, context)).toEqual({
      ...request,
      transfers: [
        { recipient, amount: "0" },
        { recipient: other, amount: "5" },
      ],
      allowZeroAmounts: true,
    });
    expect(applyFault("spentNonce", request, context).nonce).toBe(3);
    expect(applyFault("nonceAhead", request, context).nonce).toBe(5);
    expect(applyFault("priceBelowBase", request, { ...context, nextBasePrice: "7" })).toEqual({
      ...request,
      price: "6",
      priority: "0",
    });
    expect(applyFault("replaceNotOutbid", request, context)).toEqual({ ...request, price: "0", priority: "0" });
    // Without the guardian changes who signs, which the send sheet picks, and not the body.
    for (const id of ["withoutGuardian", "badSignature", "truncated", "trailingByte"] as const) {
      expect(applyFault(id, request, context)).toEqual(request);
    }
  });

  it("puts an amount above the balance only where one fits 128 bits", () => {
    const below = { ...context, balance: (MAX_AMOUNT - 1n).toString() };
    expect(faultUnavailable("amountAboveBalance", below)).toBeUndefined();
    expect(applyFault("amountAboveBalance", request, below).transfers[0]?.amount).toBe(MAX_AMOUNT.toString());
    expect(faultUnavailable("amountAboveBalance", { ...context, balance: MAX_AMOUNT.toString() })).toBe(
      "The balance is the largest amount there is: no amount is above it.",
    );
  });
});

describe("tamperRaw", () => {
  it("flips the last bit of the owner's signature, drops the last byte or adds one, and leaves the rest", () => {
    // The last byte, the end of the owner's signature.
    expect(tamperRaw("badSignature", "0x0a0b0c")).toBe("0x0a0b0d");
    expect(tamperRaw("badSignature", "0x0a0bff")).toBe("0x0a0bfe");
    expect(tamperRaw("badSignature", "0x0a0b00")).toBe("0x0a0b01");
    expect(tamperRaw("truncated", "0x0a0b0c")).toBe("0x0a0b");
    expect(tamperRaw("trailingByte", "0x0a0b0c")).toBe("0x0a0b0c00");
    for (const id of ["none", "zeroAmount", "spentNonce", "nonceAhead"] as const) {
      expect(tamperRaw(id, "0x0a0b0c")).toBe("0x0a0b0c");
    }
  });
});

describe("faultUnavailable", () => {
  it("names why a fault cannot apply, and nothing when it can", () => {
    expect(faultUnavailable("spentNonce", { ...context, nonce: 0 })).toBe(
      "The account has sent nothing yet, so it has no spent nonce.",
    );
    expect(faultUnavailable("spentNonce", context)).toBeUndefined();
    expect(faultUnavailable("priceBelowBase", { ...context, nextBasePrice: "0" })).toBe(
      "The base price is 0: no price is below it.",
    );
    expect(faultUnavailable("replaceNotOutbid", context)).toBe(
      "Needs a transaction of this account in the pool: send one, then this before a block includes it.",
    );
    expect(faultUnavailable("replaceNotOutbid", { ...context, hasPoolTx: true })).toBeUndefined();
    expect(faultUnavailable("withoutGuardian", context)).toBe(
      "Needs an account with a guardian: one of odd index funded at genesis.",
    );
    expect(faultUnavailable("withoutGuardian", { ...context, hasGuardian: true })).toBeUndefined();
  });
});

/** The refusal the node's rules give `id` put in `request` at `at`, or "accepted". */
function expected(id: FaultId, at: FaultContext = context, covered = true): string {
  const expectation = expectAnswer(id, applyFault(id, request, at), at, covered);
  return expectation.accepts ? `accepted${expectation.refusals.map((name) => ` or ${name}`).join("")}` : expectation.refusals.join(" or ");
}

describe("expectAnswer", () => {
  it("gives each fault the refusal the node's first failing check names", () => {
    expect(expected("none")).toBe("accepted");
    expect(expected("none", context, false)).toBe("BALANCE_NOT_COVERED");
    expect(expected("amountAboveBalance", context, false)).toBe("BALANCE_NOT_COVERED");
    expect(expected("zeroAmount")).toBe("ZERO_TRANSFER_AMOUNT");
    expect(expected("spentNonce")).toBe("NONCE_EXPIRED");
    expect(expected("nonceAhead")).toBe("NONCE_AHEAD");
    expect(expected("badSignature")).toBe("INVALID_SIGNATURE");
    expect(expected("truncated")).toBe("MALFORMED_TRANSACTION");
    expect(expected("trailingByte")).toBe("MALFORMED_TRANSACTION");
    expect(expected("replaceNotOutbid", { ...context, hasPoolTx: true })).toBe("MARGIN_NOT_MET");
    expect(expected("withoutGuardian", { ...context, hasGuardian: true })).toBe("SIGNER_SET_NOT_ALLOWED");
    expect(expected("none", { ...context, transfersBlocked: true })).toBe("TRANSFER_BLOCKED");
  });

  it("puts the rules of execution after the nonce and before the balance, as the executor does", () => {
    const guarded = { ...context, hasGuardian: true, transfersBlocked: true };
    // The signer set comes first among them, then the pending change.
    expect(expected("withoutGuardian", guarded, false)).toBe("SIGNER_SET_NOT_ALLOWED");
    expect(expected("none", guarded, false)).toBe("TRANSFER_BLOCKED");
    expect(expectAnswer("withoutGuardian", { ...request, nonce: 5 }, guarded, false).refusals).toEqual(["NONCE_AHEAD"]);
  });

  it("takes a price below the base price into the pool, where it waits", () => {
    const expectation = expectAnswer("priceBelowBase", applyFault("priceBelowBase", request, context), context, true);
    expect(expectation).toEqual({
      accepts: true,
      refusals: [],
      text: "Accepted, and it waits in the pool: no block takes it while its price is below the base price.",
    });
  });

  it("follows the node's order when one transaction breaks several rules", () => {
    // The bytes, the signature (the API's own check), then the node's: the Amount rule, the
    // nonce, the balance, the margin.
    expect(expectAnswer("truncated", { ...request, nonce: 1 }, context, false).refusals).toEqual(["MALFORMED_TRANSACTION"]);
    expect(expectAnswer("badSignature", { ...request, nonce: 5 }, context, false).refusals).toEqual([
      "INVALID_SIGNATURE",
    ]);
    const zeroAndSpent = { ...applyFault("zeroAmount", request, context), nonce: 1 };
    expect(expectAnswer("zeroAmount", zeroAndSpent, context, false).refusals).toEqual(["ZERO_TRANSFER_AMOUNT"]);
    expect(expectAnswer("none", { ...request, nonce: 3 }, context, false).refusals).toEqual(["NONCE_EXPIRED"]);
    expect(expectAnswer("none", request, { ...context, hasPoolTx: true }, false).refusals).toEqual([
      "BALANCE_NOT_COVERED",
    ]);
  });

  it("cannot tell whether a transfer outbids the pool transaction it does not know", () => {
    const pooled = { ...context, hasPoolTx: true };
    expect(expected("none", pooled)).toBe("accepted or MARGIN_NOT_MET");
    expect(expected("badSignature", pooled)).toBe("INVALID_SIGNATURE");
    // A price or a priority of 0 outbids nothing, below the base price or not.
    expect(expected("priceBelowBase", { ...pooled, nextBasePrice: "1" })).toBe("MARGIN_NOT_MET");
    expect(expected("priceBelowBase", { ...pooled, nextBasePrice: "7" })).toBe("MARGIN_NOT_MET");
    expect(expectAnswer("none", { ...request, priority: "0" }, pooled, true).refusals).toEqual(["MARGIN_NOT_MET"]);
  });
});

describe("expectHeld", () => {
  it("expects the node to answer where it holds the very transaction, unless its bytes or signature fail first", () => {
    const margin = expectAnswer("replaceNotOutbid", applyFault("replaceNotOutbid", request, context), { ...context, hasPoolTx: true }, true);
    expect(expectHeld("replaceNotOutbid", margin, "pool")).toEqual({
      accepts: true,
      refusals: [],
      text: "Accepted: the node already holds this very transaction in its pool (the same body, so the same hash).",
    });
    expect(expectHeld("replaceNotOutbid", margin, "waiting").accepts).toBe(true);
    const spent = expectAnswer("spentNonce", applyFault("spentNonce", request, context), context, true);
    expect(expectHeld("spentNonce", spent, "included").text).toBe(
      "Accepted: the node already holds this very transaction in a block (the same body, so the same hash).",
    );
    for (const id of ["badSignature", "truncated", "trailingByte"] as const) {
      const before = expectAnswer(id, request, context, true);
      expect(expectHeld(id, before, "included")).toBe(before);
    }
  });
});

describe("answerMatches", () => {
  const refusedAs = (code: string | undefined) => ({ kind: "refused" as const, reason: "", code });
  it("matches an accepted or refused answer against the expectation, and a lost one against nothing", () => {
    const balance = expectAnswer("none", request, context, false);
    expect(answerMatches(balance, refusedAs("BALANCE_NOT_COVERED"))).toBe(true);
    expect(answerMatches(balance, refusedAs("NONCE_AHEAD"))).toBe(false);
    expect(answerMatches(balance, refusedAs(undefined))).toBe(false);
    expect(answerMatches(balance, { kind: "accepted", hash: "0x01", where: "pool" })).toBe(false);
    const accepted = expectAnswer("none", request, context, true);
    expect(answerMatches(accepted, { kind: "accepted", hash: "0x01", where: "pool" })).toBe(true);
    expect(answerMatches(accepted, { kind: "unconfirmed", hash: "0x01", reason: "timed out" })).toBeUndefined();
  });
});

describe("poolStop", () => {
  it("stops a review with the checks on, warns with them off, and says nothing of an empty pool", () => {
    const warnings: string[] = [];
    expect(poolStop({ poolTx: undefined }, false, warnings)).toBeUndefined();
    expect(poolStop({ poolTx: undefined }, true, warnings)).toBeUndefined();
    expect(warnings).toEqual([]);
    expect(poolStop({ poolTx: { hash: "0x01" } }, false, warnings)).toBe(POOL_TAKEN);
    expect(warnings).toEqual([]);
    expect(poolStop({ poolTx: { hash: "0x01" } }, true, warnings)).toBeUndefined();
    expect(warnings).toEqual([POOL_TAKEN]);
  });
});
