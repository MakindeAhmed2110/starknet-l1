import { describe, expect, it } from "vitest";

import { MAX_AMOUNT } from "./amounts";
import {
  FAULTS,
  type FaultContext,
  type FaultId,
  answerMatches,
  applyFault,
  expectAnswer,
  expectHeld,
  faultUnavailable,
  PENDING_WARNING,
  pendingStop,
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
  hasPending: false,
  hasGuardian: false,
  transfersBlocked: false,
  hasRecipient: true,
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
    expect(applyFault("priorityAbovePrice", request, context)).toEqual({ ...request, priority: "3" });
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
    expect(tamperRaw("badSignature", "0x0a0b0c")).toBe("0x0a0a0c");
    expect(tamperRaw("badSignature", "0x0a0bff")).toBe("0x0a0aff");
    expect(tamperRaw("badSignature", "0x0a0b00")).toBe("0x0a0a00");
    expect(tamperRaw("truncated", "0x0a0b0c")).toBe("0x0a0b");
    expect(tamperRaw("trailingByte", "0x0a0b0c")).toBe("0x0a0b0c00");
    for (const id of ["none", "zeroAmount", "spentNonce", "nonceAhead"] as const) {
      expect(tamperRaw(id, "0x0a0b0c")).toBe("0x0a0b0c");
    }
  });
});

describe("faultUnavailable", () => {
  it("requires a recipient only for faults that change the first amount", () => {
    const withRecipient = { ...context, hasPending: true, hasGuardian: true };
    const withoutRecipient = { ...withRecipient, hasRecipient: false };
    for (const { id } of FAULTS) {
      expect(faultUnavailable(id, withRecipient), id).toBeUndefined();
      const expectedReason = ["zeroAmount", "amountAboveBalance"].includes(id)
        ? "Add a recipient to change the amount."
        : undefined;
      expect(faultUnavailable(id, withoutRecipient), id).toBe(expectedReason);
    }
  });

  it("names why a fault cannot apply, and nothing when it can", () => {
    expect(faultUnavailable("spentNonce", { ...context, nonce: 0 })).toBe(
      "The account has sent nothing yet, so it has no spent nonce.",
    );
    expect(faultUnavailable("spentNonce", context)).toBeUndefined();
    expect(faultUnavailable("priceBelowBase", { ...context, nextBasePrice: "0" })).toBe(
      "The base price is 0: no price is below it.",
    );
    expect(faultUnavailable("replaceNotOutbid", context)).toBe(
      "Send a transaction from this wallet first, then try again before it reaches a block.",
    );
    expect(faultUnavailable("replaceNotOutbid", { ...context, hasPending: true })).toBeUndefined();
    expect(faultUnavailable("withoutGuardian", context)).toBe(
      "Needs an account with a guardian: one of odd index funded at genesis.",
    );
    expect(faultUnavailable("withoutGuardian", { ...context, hasGuardian: true })).toBeUndefined();
  });
});

function immediate(covered: boolean) {
  return { waits: false, balanceAfter: covered ? "0" : null };
}

function expected(id: FaultId, at: FaultContext = context, covered = true): string {
  const expectation = expectAnswer(id, applyFault(id, request, at), at, immediate(covered));
  return expectation.accepts ? `accepted${expectation.refusals.map((name) => ` or ${name}`).join("")}` : expectation.refusals.join(" or ");
}

describe("expectAnswer", () => {
  it("requires just the fee when an overdrawn transfer waits", () => {
    const payment = applyFault("amountAboveBalance", request, context);
    const exact = { waits: true, balanceAfter: "0" };
    expect(expectAnswer("amountAboveBalance", payment, context, exact).accepts).toBe(true);
    const short = { waits: true, balanceAfter: null };
    expect(expectAnswer("amountAboveBalance", payment, context, short).refusals).toEqual(["INSUFFICIENT_FUNDS"]);
  });

  it("gives each fault the refusal the node's first failing check names", () => {
    expect(expected("none")).toBe("accepted");
    expect(expected("none", context, false)).toBe("INSUFFICIENT_FUNDS");
    expect(expected("amountAboveBalance", context, false)).toBe("INSUFFICIENT_FUNDS");
    expect(expected("zeroAmount")).toBe("ZERO_TRANSFER_AMOUNT");
    expect(expected("priorityAbovePrice")).toBe("PRIORITY_ABOVE_PRICE");
    expect(expected("spentNonce")).toBe("NONCE_TOO_LOW");
    expect(expected("nonceAhead")).toBe("NONCE_TOO_HIGH");
    expect(expected("badSignature")).toBe("INVALID_SIGNATURE");
    expect(expected("truncated")).toBe("MALFORMED_TRANSACTION");
    expect(expected("trailingByte")).toBe("MALFORMED_TRANSACTION");
    expect(expected("replaceNotOutbid", { ...context, hasPending: true })).toBe("accepted or REPLACEMENT_UNDERPRICED");
    expect(expected("withoutGuardian", { ...context, hasGuardian: true })).toBe("SIGNATURE_COUNT_MISMATCH");
    expect(expected("none", { ...context, transfersBlocked: true })).toBe("TRANSFER_BLOCKED");
  });

  it("puts the rules of execution after the nonce and before the balance, as the executor does", () => {
    const guarded = { ...context, hasGuardian: true, transfersBlocked: true };
    // The row's required signatures are checked before the pending change.
    expect(expected("withoutGuardian", guarded, false)).toBe("SIGNATURE_COUNT_MISMATCH");
    expect(expected("none", guarded, false)).toBe("TRANSFER_BLOCKED");
    expect(expectAnswer("withoutGuardian", { ...request, nonce: 5 }, guarded, immediate(false)).refusals).toEqual(["NONCE_TOO_HIGH"]);
  });

  it("takes a price below the base price into the pool, where it waits", () => {
    const expectation = expectAnswer("priceBelowBase", applyFault("priceBelowBase", request, context), context, immediate(true));
    expect(expectation).toEqual({
      accepts: true,
      refusals: [],
      text: "Accepted, and it waits in the pool: no block takes it while its price is below the base price.",
    });
  });

  it("follows the node's order when one transaction breaks several rules", () => {
    // The bytes, the signature (the API's own check), then the node's: the Amount rule, the
    // nonce, the balance, the margin.
    expect(expectAnswer("truncated", { ...request, nonce: 1 }, context, immediate(false)).refusals).toEqual(["MALFORMED_TRANSACTION"]);
    expect(expectAnswer("badSignature", { ...request, nonce: 5 }, context, immediate(false)).refusals).toEqual([
      "INVALID_SIGNATURE",
    ]);
    const zeroAndSpent = { ...applyFault("zeroAmount", request, context), nonce: 1 };
    expect(expectAnswer("zeroAmount", zeroAndSpent, context, immediate(false)).refusals).toEqual(["ZERO_TRANSFER_AMOUNT"]);
    // The node checks the priority, which the body holds before its transfers, first.
    const priorityAndZero = { ...zeroAndSpent, priority: "3" };
    expect(expectAnswer("zeroAmount", priorityAndZero, context, immediate(false)).refusals).toEqual(["PRIORITY_ABOVE_PRICE"]);
    expect(expectAnswer("none", { ...request, nonce: 3 }, context, immediate(false)).refusals).toEqual(["NONCE_TOO_LOW"]);
    expect(expectAnswer("none", request, { ...context, hasPending: true }, immediate(false)).refusals).toEqual([
      "INSUFFICIENT_FUNDS",
    ]);
  });

  it("cannot tell whether a transfer outbids the pool transaction it does not know", () => {
    const pooled = { ...context, hasPending: true };
    expect(expected("none", pooled)).toBe("accepted or REPLACEMENT_UNDERPRICED");
    expect(expected("badSignature", pooled)).toBe("INVALID_SIGNATURE");
    // A locally pending transaction might have left the pool.
    expect(expected("priceBelowBase", { ...pooled, nextBasePrice: "1" })).toBe("accepted or REPLACEMENT_UNDERPRICED");
    expect(expected("priceBelowBase", { ...pooled, nextBasePrice: "7" })).toBe("accepted or REPLACEMENT_UNDERPRICED");
    expect(expectAnswer("none", { ...request, priority: "0" }, pooled, immediate(true)).refusals).toEqual(["REPLACEMENT_UNDERPRICED"]);
  });
});

describe("expectHeld", () => {
  it("expects the node to answer where it holds the very transaction, unless its bytes or signature fail first", () => {
    const margin = expectAnswer("replaceNotOutbid", applyFault("replaceNotOutbid", request, context), { ...context, hasPending: true }, immediate(true));
    expect(expectHeld("replaceNotOutbid", margin, "waiting").accepts).toBe(true);
    const spent = expectAnswer("spentNonce", applyFault("spentNonce", request, context), context, immediate(true));
    expect(expectHeld("spentNonce", spent, "included").text).toBe(
      "Accepted: the node already holds this very transaction in a block (the same body, so the same hash).",
    );
    for (const id of ["badSignature", "truncated", "trailingByte"] as const) {
      const before = expectAnswer(id, request, context, immediate(true));
      expect(expectHeld(id, before, "included")).toBe(before);
    }
  });
});

describe("answerMatches", () => {
  const refusedAs = (code: string | undefined) => ({ kind: "refused" as const, reason: "", code });
  it("matches an accepted or refused answer against the expectation, and a lost one against nothing", () => {
    const balance = expectAnswer("none", request, context, immediate(false));
    expect(answerMatches(balance, refusedAs("INSUFFICIENT_FUNDS"))).toBe(true);
    expect(answerMatches(balance, refusedAs("NONCE_TOO_HIGH"))).toBe(false);
    expect(answerMatches(balance, refusedAs(undefined))).toBe(false);
    expect(answerMatches(balance, { kind: "accepted", hash: "0x01", where: "pool" })).toBe(false);
    const accepted = expectAnswer("none", request, context, immediate(true));
    expect(answerMatches(accepted, { kind: "accepted", hash: "0x01", where: "pool" })).toBe(true);
    expect(answerMatches(accepted, { kind: "unconfirmed", hash: "0x01", reason: "timed out" })).toBeUndefined();
  });
});

describe("pendingStop", () => {
  it("stops a review with the checks on, warns with them off, and says nothing of an unused nonce", () => {
    const warnings: string[] = [];
    expect(pendingStop(false, false, warnings)).toBeUndefined();
    expect(pendingStop(false, true, warnings)).toBeUndefined();
    expect(warnings).toEqual([]);
    expect(pendingStop(true, false, warnings)).toBe(PENDING_WARNING);
    expect(warnings).toEqual([]);
    expect(pendingStop(true, true, warnings)).toBeUndefined();
    expect(warnings).toEqual([PENDING_WARNING]);
  });
});
