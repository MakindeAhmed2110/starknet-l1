/**
 * Recovery: a change the guardian signs alone, under a change rule of the account that needs
 * the guardian and no owner, which replaces the account's keys. The policy in force chooses
 * the wait.
 */
import { type Expectation, expectActionAnswer, refused } from "./faults";
import { brokenReplacementRule } from "./policyChange";
import type { DelayParams, PendingChange } from "./nodeApi";
import type { KeySlot, PolicyView, Triplet } from "./signer/protocol";

/** Whether `row` lets the guardian alone change the policy. */
export const isRecoveryRow = (row: Triplet): boolean => row.guardianRequired && row.ownerThreshold === 0;

/** The index of `policy`'s first change rule the guardian signs alone; `undefined` for none. */
export function recoveryRowIndex(policy: PolicyView): number | undefined {
  const index = policy.changePolicyTriplets.findIndex(isRecoveryRow);
  return index < 0 ? undefined : index;
}

/**
 * `policy` with a recovery rule after its change rules, waiting `delay` (a delay tag), when
 * `on`; without any recovery rule when not. A rule already there keeps its place and delay.
 */
export function withRecoveryRow(policy: PolicyView, on: boolean, delay: number): PolicyView {
  const has = recoveryRowIndex(policy) !== undefined;
  if (on === has) return policy;
  const changePolicyTriplets = on
    ? [...policy.changePolicyTriplets, { guardianRequired: true, ownerThreshold: 0, delay }]
    : policy.changePolicyTriplets.filter((row) => !isRecoveryRow(row));
  return { ...policy, changePolicyTriplets };
}

/** The line a change that replaces the account's keys with one new key of `scheme` shows for them. */
export function newKeyLine(scheme: string): string {
  return `Keys · one new ${scheme} key, made in this browser`;
}

/** `policy` with `key` as its one key: what a recovery or a key rotation to `key` proposes. */
export function withOneKey(policy: PolicyView, key: KeySlot): PolicyView {
  return { ...policy, keys: [{ slots: [key] }] };
}

/** Whether `policy` names a key of `key`'s scheme and public key. */
export function namesKey(policy: PolicyView, key: KeySlot): boolean {
  return policy.keys.some((logical) =>
    logical.slots.some((slot) => slot.schemeType === key.schemeType && slot.publicKey === key.publicKey),
  );
}

/**
 * The newest of `candidates` (oldest first) whose key `policy` names; `undefined` when it names
 * none of them.
 */
export function keyInForce<Candidate extends { keySlot: KeySlot }>(
  policy: PolicyView,
  candidates: readonly Candidate[],
): Candidate | undefined {
  return [...candidates].reverse().find((candidate) => namesKey(policy, candidate.keySlot));
}

export interface RecoveryContext {
  /** The recovered account's policy in force. */
  policy: PolicyView;
  /** The account's nonce, as read. */
  nonce: number;
  /** The change that waits, which the recovery replaces; `undefined` for none. */
  pending: PendingChange | undefined;
  /** The head's timestamp. */
  now: number;
  params: DelayParams;
}

/** The rule of the node's that a recovery at `tripletIndex` and `priority` breaks; `undefined` for none. */
export function brokenRecoveryRule(
  tripletIndex: number,
  priority: string,
  context: RecoveryContext,
): { refusal: string; text: string } | undefined {
  const row = context.policy.changePolicyTriplets[tripletIndex];
  if (row === undefined) return { refusal: "INVALID_TRIPLET_INDEX", text: "This account has no such change rule." };
  if (!isRecoveryRow(row)) {
    return {
      refusal: "SIGNATURE_COUNT_MISMATCH",
      text: "No change rule of this account lets the guardian sign alone: Policy adds one.",
    };
  }
  const replacement = brokenReplacementRule(row, context.pending, context.now);
  if (replacement) return replacement;
  if (BigInt(priority) > BigInt(context.params.maxPolicyChangeTip)) {
    return { refusal: "PRIORITY_ABOVE_CAP", text: "The priority exceeds the cap on changes." };
  }
  return undefined;
}

/** What the node answers a recovery at `tripletIndex`, with its fee `covered` or not. */
export function expectRecoveryAnswer(
  tripletIndex: number,
  priority: string,
  context: RecoveryContext,
  covered: boolean,
  hasPending: boolean,
): Expectation {
  const broken = brokenRecoveryRule(tripletIndex, priority, context);
  return expectActionAnswer({
    bytes: undefined,
    sentNonce: context.nonce,
    accountNonce: context.nonce,
    rule: broken && refused(broken.refusal, broken.text),
    covered,
    balanceCovers: "the fee",
    hasPending,
  });
}
