/** Build a complete replacement without changing unedited keys, roles, or rule order. */
import { DELAY_SECONDS, formatDuration } from "./duration";
import { type Expectation, expectActionAnswer, refused } from "./faults";
import type { DelayParams, PendingChange } from "./nodeApi";
import { recoveryRowIndex, withRecoveryRow } from "./recovery";
import type { PolicyView, SigningMode, Triplet } from "./signer/protocol";

export interface PolicyForm {
  transferDelay: number;
  changeDelay: number;
  watchers: string[];
  alerts: boolean;
  /** Whether a change rule lets the guardian alone replace the keys. */
  recovery: boolean;
}

export function formOf(policy: PolicyView): PolicyForm {
  return {
    transferDelay: policy.transferTriplets[0]!.delay,
    changeDelay: policy.changePolicyTriplets[0]!.delay,
    watchers: policy.watchers,
    alerts: policy.thresholdAsWatcher !== null,
    recovery: recoveryRowIndex(policy) !== undefined,
  };
}

function firstDelay(rows: Triplet[], delay: number): Triplet[] {
  return rows.map((row, i) => i === 0 ? { ...row, delay } : row);
}

/** `policy` with `form`'s fields. A recovery rule it adds waits as long as the first change rule. */
export function changeFrom(policy: PolicyView, form: PolicyForm): PolicyView {
  const edited = {
    ...policy,
    transferTriplets: firstDelay(policy.transferTriplets, form.transferDelay),
    changePolicyTriplets: firstDelay(policy.changePolicyTriplets, form.changeDelay),
    watchers: form.watchers.map((id) => id.toLowerCase()).sort(),
    thresholdAsWatcher: form.alerts ? (policy.thresholdAsWatcher ?? 1) : null,
  };
  return withRecoveryRow(edited, form.recovery, form.changeDelay);
}

export function delayText(tag: number): string {
  return tag === 0 ? "none" : formatDuration(DELAY_SECONDS[tag]!);
}

export function describeRule(rule: Triplet): string {
  const owners = rule.ownerThreshold === 1 ? "1 owner" : rule.ownerThreshold + " owners";
  const who = rule.ownerThreshold === 0 ? "Guardian" : owners + (rule.guardianRequired ? " and guardian" : "");
  return who + " · " + (rule.delay === 0 ? "immediate" : delayText(rule.delay));
}

export function describeChange(change: PolicyView, labelOf: (address: string) => string): string[] {
  return [
    ...change.transferTriplets.map((row, i) => "Transfer " + (i + 1) + " · " + describeRule(row)),
    ...change.changePolicyTriplets.map((row, i) => "Policy " + (i + 1) + " · " + describeRule(row)),
    "Guardian · " + (change.guardian ? labelOf(change.guardian) : "none"),
    "Watchers · " + (change.watchers.map(labelOf).join(", ") || "none"),
    "Alert signing · " + (change.thresholdAsWatcher ?? "disabled"),
  ];
}

export interface ChangeContext {
  address: string;
  policy: PolicyView;
  nonce: number;
  pending?: PendingChange;
  now: number;
  params: DelayParams;
}

export interface ChangeDraft {
  nonce: number;
  priority: string;
  signingMode: SigningMode;
  tripletIndex: number;
  proposedPolicy: PolicyView;
}

export function brokenChangeRule(draft: ChangeDraft, context: ChangeContext) {
  const row = context.policy.changePolicyTriplets[draft.tripletIndex];
  if (!row) return { refusal: "INVALID_TRIPLET_INDEX", text: "This account has no such change rule." };
  if (row.ownerThreshold !== 1 || row.guardianRequired !== (draft.signingMode === "both")) {
    return { refusal: "SIGNATURE_COUNT_MISMATCH", text: "The selected rule requires different signatures." };
  }
  if (draft.proposedPolicy.guardian === context.address) {
    return { refusal: "INVALID_ACCOUNT_POLICY", text: "An account cannot guard itself." };
  }
  const replacement = brokenReplacementRule(row, context.pending, context.now);
  if (replacement) return replacement;
  if (BigInt(draft.priority) > BigInt(context.params.maxPolicyChangeTip)) {
    return { refusal: "PRIORITY_ABOVE_CAP", text: "The priority exceeds the cap on changes." };
  }
  return undefined;
}

/**
 * The rule of the node's that a change under `row` breaks by replacing `pending`, the change that
 * waits, at the head's timestamp `now`; `undefined` for none, or with no change waiting. A
 * recovery is a change too, and replaces one the same way.
 */
export function brokenReplacementRule(
  row: Triplet,
  pending: PendingChange | undefined,
  now: number,
): { refusal: string; text: string } | undefined {
  if (!pending) return undefined;
  const delay = DELAY_SECONDS[row.delay]!;
  const previous = pending.ownDueAt - pending.requestedAt;
  if (delay > previous) {
    return { refusal: "CHANGE_DELAY_LONGER_THAN_PENDING", text: "A longer delay cannot replace the pending change." };
  }
  if (delay === previous && now < pending.requestedAt + 300) {
    return { refusal: "CHANGE_REPLACEMENT_TOO_EARLY", text: "Wait five minutes to replace a change with the same delay." };
  }
  return undefined;
}

export type ChangeFaultId =
  | "none"
  | "spentNonce"
  | "nonceAhead"
  | "unknownRule"
  | "namesItself"
  | "withoutGuardian"
  | "longerDelay"
  | "insideSpacing"
  | "priorityAboveCap"
  | "badSignature"
  | "truncated";

export interface ChangeFault {
  id: ChangeFaultId;
  label: string;
  detail: string;
}

export const CHANGE_FAULTS: readonly ChangeFault[] = [
  { id: "none", label: "No fault", detail: "The change as you built it, sent even when a check would stop it." },
  { id: "spentNonce", label: "Spent nonce", detail: "The nonce before the account's." },
  { id: "nonceAhead", label: "Nonce ahead", detail: "The nonce after the account's." },
  { id: "unknownRule", label: "Unknown rule", detail: "Sign for a change rule the account does not list." },
  { id: "namesItself", label: "Names itself", detail: "Name this account as its own guardian." },
  { id: "withoutGuardian", label: "Missing guardian", detail: "Omit a required guardian signature." },
  { id: "longerDelay", label: "Longer delay", detail: "Replace a pending change with a slower one." },
  { id: "insideSpacing", label: "Inside the spacing", detail: "Replace an equal delay before five minutes pass." },
  { id: "priorityAboveCap", label: "Priority above the cap", detail: "A priority 1 above the network's cap for a change, at a price as high." },
  { id: "badSignature", label: "Broken signature", detail: "One bit of the last signature flipped." },
  { id: "truncated", label: "Truncated bytes", detail: "The encoding without its last byte." },
];

function faultIndex(id: ChangeFaultId, context: ChangeContext): number | undefined {
  const rows = context.policy.changePolicyTriplets;
  const pending = context.pending;
  switch (id) {
    case "unknownRule":
      return rows.length < 6 ? rows.length : undefined;
    case "withoutGuardian":
      return rows.findIndex((row) => row.guardianRequired && row.ownerThreshold === 1);
    case "longerDelay":
      return pending && rows.findIndex((row) =>
        row.ownerThreshold === 1 && DELAY_SECONDS[row.delay]! > pending.ownDueAt - pending.requestedAt,
      );
    case "insideSpacing":
      return pending && context.now < pending.requestedAt + 300 ? pending.tripletIndex : undefined;
    default:
      return 0;
  }
}

export function changeFaultUnavailable(id: ChangeFaultId, context: ChangeContext): string | undefined {
  if (id === "spentNonce" && !context.nonce) return "The account has no spent nonce.";
  const index = faultIndex(id, context);
  if (index === undefined || index < 0) return "No matching rule or pending change.";
  return undefined;
}

export function applyChangeFault(id: ChangeFaultId, draft: ChangeDraft, context: ChangeContext): ChangeDraft {
  switch (id) {
    case "spentNonce":
      return { ...draft, nonce: Math.max(context.nonce - 1, 0) };
    case "nonceAhead":
      return { ...draft, nonce: context.nonce + 1 };
    case "namesItself":
      return { ...draft, proposedPolicy: { ...draft.proposedPolicy, guardian: context.address } };
    case "unknownRule":
    case "withoutGuardian":
    case "longerDelay":
    case "insideSpacing": {
      const tripletIndex = faultIndex(id, context) ?? draft.tripletIndex;
      const both = context.policy.changePolicyTriplets[tripletIndex]?.guardianRequired && id !== "withoutGuardian";
      return { ...draft, tripletIndex, signingMode: both ? "both" : "owner" };
    }
    case "priorityAboveCap":
      return { ...draft, priority: (BigInt(context.params.maxPolicyChangeTip) + 1n).toString() };
    default:
      return draft;
  }
}

export function expectChangeAnswer(
  id: ChangeFaultId,
  draft: ChangeDraft,
  context: ChangeContext,
  covered: boolean,
  hasPending: boolean,
): Expectation {
  const broken = brokenChangeRule(draft, context);
  return expectActionAnswer({
    bytes: id === "truncated" ? "malformed" : id === "badSignature" ? "badSignature" : undefined,
    sentNonce: draft.nonce,
    accountNonce: context.nonce,
    rule: broken && refused(broken.refusal, broken.text),
    covered,
    balanceCovers: "the fee",
    hasPending,
  });
}
