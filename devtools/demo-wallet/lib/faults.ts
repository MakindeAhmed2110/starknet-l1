/**
 * Faults the wallet can put in a transfer on purpose, with its checks off, to see how the node
 * answers a transaction it must not take, and the answer the node's admission rules give for
 * each (`docs/DEVNET.md`, the API's errors).
 *
 * A chain block never holds a transaction that fails: the node refuses it when it is submitted,
 * so the refusal is what a fault shows. `spq_submitTransaction` checks a submission in this
 * order: the bytes decode; the signature verifies (the API checks it before handing the
 * transaction to the node); the node holds this very transaction already, which it answers with
 * where it is; no block could ever include it (a zero amount); the nonce; the signer set the
 * account allows (`SIGNER_SET_NOT_ALLOWED`); a config change that blocks its transfers
 * (`TRANSFER_BLOCKED`); the balance; the replacement margin against the account's pool
 * transaction.
 */

import { MAX_AMOUNT } from "./amounts";
import type { AlertFaultId } from "./alerts";
import type { ChangeFaultId } from "./configChange";
import type { SubmitOutcome } from "./nodeApi";
import type { TransferRequest } from "./signer/protocol";

export type FaultId =
  | "none"
  | "amountAboveBalance"
  | "zeroAmount"
  | "spentNonce"
  | "nonceAhead"
  | "priceBelowBase"
  | "replaceNotOutbid"
  | "withoutGuardian"
  | "badSignature"
  | "truncated"
  | "trailingByte";

/** What the faults read of the sender and the chain, as the Send form reads them before signing. */
export interface FaultContext {
  /** The sender's nonce. */
  nonce: number;
  /** The sender's balance, a decimal string. */
  balance: string;
  /** The base price of the next block, a decimal string. */
  nextBasePrice: string;
  /** Whether the node holds a transaction of the sender in its pool. */
  hasPoolTx: boolean;
  /** Whether the sender has a guardian, which co-signs its transfers. */
  hasGuardian: boolean;
  /** Whether a config change of the sender waits and is not due, which blocks its transfers. */
  transfersBlocked: boolean;
}

export interface Fault {
  id: FaultId;
  /** What the fault is, as the picker names it. */
  label: string;
  /** What it changes in the transaction. */
  detail: string;
}

export const FAULTS: readonly Fault[] = [
  { id: "none", label: "No fault", detail: "The transaction as you built it, sent even when a check would stop it." },
  { id: "amountAboveBalance", label: "Amount above the balance", detail: "The first transfer sends the balance plus 1." },
  { id: "zeroAmount", label: "Zero amount", detail: "The first transfer sends 0." },
  { id: "spentNonce", label: "Spent nonce", detail: "The nonce before the account's." },
  { id: "nonceAhead", label: "Nonce ahead", detail: "The nonce after the account's." },
  {
    id: "priceBelowBase",
    label: "Price below the base price",
    detail: "A price 1 below the next block's base price, and no tip. It holds the account's place in the pool.",
  },
  {
    id: "replaceNotOutbid",
    label: "Replace without outbidding",
    detail: "The pool transaction's nonce at a price and tip of 0.",
  },
  {
    id: "withoutGuardian",
    label: "Without the guardian",
    detail: "Signed by the owner alone, on an account whose guardian co-signs its transfers.",
  },
  { id: "badSignature", label: "Broken signature", detail: "The last bit of the last signature flipped." },
  { id: "truncated", label: "Truncated bytes", detail: "The encoding without its last byte." },
  { id: "trailingByte", label: "A byte too many", detail: "The encoding with a zero byte after it." },
];

/** Why `id` cannot apply to a transfer now; `undefined` when it can. */
export function faultUnavailable(id: FaultId, context: FaultContext): string | undefined {
  switch (id) {
    case "amountAboveBalance":
      return BigInt(context.balance) >= MAX_AMOUNT
        ? "The balance is the largest amount there is: no amount is above it."
        : undefined;
    case "spentNonce":
      return context.nonce === 0 ? "The account has sent nothing yet, so it has no spent nonce." : undefined;
    case "priceBelowBase":
      return BigInt(context.nextBasePrice) === 0n ? "The base price is 0: no price is below it." : undefined;
    case "replaceNotOutbid":
      return context.hasPoolTx
        ? undefined
        : "Needs a transaction of this account in the pool: send one, then this before a block includes it.";
    case "withoutGuardian":
      return context.hasGuardian ? undefined : "Needs an account with a guardian: one of odd index funded at genesis.";
    default:
      return undefined;
  }
}

/** `request` with the fault `id` put in its body; faults in the bytes leave it as it is. */
export function applyFault(id: FaultId, request: TransferRequest, context: FaultContext): TransferRequest {
  const withFirstAmount = (amount: string): TransferRequest["transfers"] =>
    request.transfers.map((transfer, index) => (index === 0 ? { ...transfer, amount } : transfer));
  switch (id) {
    case "amountAboveBalance":
      // Unavailable at the largest balance (`faultUnavailable`), so it fits 128 bits.
      return { ...request, transfers: withFirstAmount((BigInt(context.balance) + 1n).toString()) };
    case "zeroAmount":
      return { ...request, transfers: withFirstAmount("0"), allowZeroAmounts: true };
    case "spentNonce":
      return { ...request, nonce: Math.max(context.nonce - 1, 0) };
    case "nonceAhead":
      return { ...request, nonce: context.nonce + 1 };
    case "priceBelowBase": {
      const base = BigInt(context.nextBasePrice);
      return { ...request, price: (base > 0n ? base - 1n : 0n).toString(), priority: "0" };
    }
    case "replaceNotOutbid":
      return { ...request, nonce: context.nonce, price: "0", priority: "0" };
    default:
      return request;
  }
}

/** The signed encoding `raw` (`0x` hex) with the fault `id` put in its bytes. */
export function tamperRaw(id: FaultId | ChangeFaultId | AlertFaultId, raw: string): string {
  switch (id) {
    case "badSignature": {
      // The last signature ends the encoding: the owner's, or with a guardian the guardian's
      // (the signer's test `the_owner_s_signature_ends_the_encoding`).
      const at = raw.length - 2;
      const byte = Number.parseInt(raw.slice(at, at + 2), 16);
      return raw.slice(0, at) + (byte ^ 1).toString(16).padStart(2, "0") + raw.slice(at + 2);
    }
    case "truncated":
      return raw.slice(0, -2);
    case "trailingByte":
      return raw + "00";
    default:
      return raw;
  }
}

/** The answer the node's rules give a transfer: accepted, or refused under one of `refusals`. */
export interface Expectation {
  /** Whether the node may accept it. */
  accepts: boolean;
  /** The refusals it may answer with, by name. */
  refusals: string[];
  /** The expectation, for a person. */
  text: string;
}

/** A refusal under `name`, explained by `text`. */
export const refused = (name: string, text: string): Expectation => ({ accepts: false, refusals: [name], text });

/** What the node's checks read of a transaction it is sent, in the order it makes them. */
export interface ActionChecks {
  /** A fault in the signed bytes: they do not decode, or the signature does not verify. */
  bytes: "malformed" | "badSignature" | undefined;
  /** The refusal of a check of the body alone, which the node makes before the nonce's. */
  beforeNonce?: Expectation;
  /** The nonce the transaction uses. */
  sentNonce: number;
  /** The nonce its sender is at. */
  accountNonce: number;
  /** The refusal of the first of the action's own rules that fails; `undefined` when all pass. */
  rule: Expectation | undefined;
  /** Whether the sender's balance covers what the transaction can take. */
  covered: boolean;
  /** What the balance must cover, for the refusal's text: "the fee", "the amounts and the fee". */
  balanceCovers: string;
  /** Whether the node holds a transaction of the sender in its pool, which this one may replace. */
  hasPoolTx: boolean;
  /** Whether its price or its priority is 0, which outbids nothing. */
  outbidsNothing: boolean;
  /** The answer once every check passes and nothing is replaced; "Accepted." when left out. */
  accepted?: Expectation;
}

/**
 * The node's answer to a transaction, from its checks in their order: the bytes, the signature
 * (the API verifies it before the node reads any state), a check of the body alone, the nonce,
 * the action's own rules, the balance, and the margin over the pool transaction it replaces.
 * The first that fails names the refusal.
 */
export function expectActionAnswer(checks: ActionChecks): Expectation {
  if (checks.bytes === "malformed") return refused("MALFORMED_TRANSACTION", "Refused: the bytes do not decode.");
  if (checks.bytes === "badSignature") return refused("INVALID_SIGNATURE", "Refused: the signature does not verify.");
  if (checks.beforeNonce !== undefined) return checks.beforeNonce;
  if (checks.sentNonce < checks.accountNonce) return refused("NONCE_EXPIRED", "Refused: the account already used this nonce.");
  if (checks.sentNonce > checks.accountNonce) return refused("NONCE_AHEAD", "Refused: the nonce is ahead of the account's.");
  if (checks.rule !== undefined) return checks.rule;
  if (!checks.covered) return refused("BALANCE_NOT_COVERED", `Refused: the balance does not cover ${checks.balanceCovers}.`);
  if (checks.hasPoolTx) {
    // A replacement must raise both the price and the priority, and one of 0 raises nothing.
    if (checks.outbidsNothing) {
      return refused("MARGIN_NOT_MET", "Refused: it does not outbid the account's pool transaction.");
    }
    return {
      accepts: true,
      refusals: ["MARGIN_NOT_MET"],
      text: "Replaces the account's pool transaction if both its prices beat it by the node's margin; refused with MARGIN_NOT_MET if not.",
    };
  }
  return checks.accepted ?? { accepts: true, refusals: [], text: "Accepted." };
}

/**
 * What the node should answer `request` (as signed, with the fault `id`), sent by an account at
 * `context`, where `covered` says whether its balance covers the amounts and the most the fee can
 * be.
 */
export function expectAnswer(
  id: FaultId,
  request: TransferRequest,
  context: FaultContext,
  covered: boolean,
): Expectation {
  return expectActionAnswer({
    bytes: id === "truncated" || id === "trailingByte" ? "malformed" : id === "badSignature" ? "badSignature" : undefined,
    beforeNonce: request.transfers.some((transfer) => BigInt(transfer.amount) === 0n)
      ? refused("ZERO_TRANSFER_AMOUNT", "Refused: no block can include a transfer of 0.")
      : undefined,
    sentNonce: request.nonce,
    accountNonce: context.nonce,
    // The rules of execution come in their order, before the balance's.
    rule:
      id === "withoutGuardian"
        ? refused(
            "SIGNER_SET_NOT_ALLOWED",
            "Refused: on an account with a guardian, the owner and the guardian sign a transfer together.",
          )
        : context.transfersBlocked
          ? refused("TRANSFER_BLOCKED", "Refused: a config change of this account waits, and blocks its transfers until it is due.")
          : undefined,
    covered,
    balanceCovers: "the amounts and the fee",
    hasPoolTx: context.hasPoolTx,
    outbidsNothing: BigInt(request.price) === 0n || BigInt(request.priority) === 0n,
    accepted:
      BigInt(request.price) < BigInt(context.nextBasePrice)
        ? {
            accepts: true,
            refusals: [],
            text: "Accepted, and it waits in the pool: no block takes it while its price is below the base price.",
          }
        : undefined,
  });
}

/** Where the node holds a transaction already: its status as `spq_getTransactionStatus` reads it. */
export type HeldAt = "pool" | "waiting" | "included";

const HELD_TEXT: Record<HeldAt, string> = {
  pool: "in its pool",
  waiting: "among the transactions it holds waiting",
  included: "in a block",
};

/**
 * `expected` for a transfer the node holds already, at `heldAt`: the same body as one it has (a
 * hash covers the body alone), so the very transaction. Once its bytes decode and its signature
 * verifies, the node answers where it holds it, whatever the fault in the body.
 */
export function expectHeld(id: FaultId, expected: Expectation, heldAt: HeldAt): Expectation {
  if (id === "truncated" || id === "trailingByte" || id === "badSignature") {
    return expected;
  }
  return {
    accepts: true,
    refusals: [],
    text: `Accepted: the node already holds this very transaction ${HELD_TEXT[heldAt]} (the same body, so the same hash).`,
  };
}

/**
 * Whether the node's `answer` is what `expected` says: `undefined` when submission is unconfirmed, and
 * so says nothing.
 */
export function answerMatches(expected: Expectation, answer: SubmitOutcome): boolean | undefined {
  switch (answer.kind) {
    case "accepted":
      return expected.accepts;
    case "refused":
      return answer.code !== undefined && expected.refusals.includes(answer.code);
    case "unconfirmed":
      return undefined;
  }
}

/** What the wallet says of an account with a transaction in the pool, which holds one per account. */
export const POOL_TAKEN =
  "This account has a transaction in the pool. The pool holds one per account: send once it is in a block.";

/**
 * For an account read with a transaction in the pool (`poolTx` set): with the checks on, the
 * error that stops the review; with them off, `undefined`, and the text joins `warnings`.
 * `undefined` too when the pool holds nothing of the account.
 */
export function poolStop(account: { poolTx?: unknown }, checksOff: boolean, warnings: string[]): string | undefined {
  if (account.poolTx === undefined) return undefined;
  if (!checksOff) return POOL_TAKEN;
  warnings.push(POOL_TAKEN);
  return undefined;
}
