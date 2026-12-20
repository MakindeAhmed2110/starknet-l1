/**
 * Recovery: a change the guardian signs alone, under a change rule of the account that needs
 * the guardian and no owner, which replaces the account's keys. The policy in force chooses
 * the wait.
 */
import { randomSeedHex, type ReplacementKey } from "./accounts";
import { type Expectation, expectActionAnswer, refused } from "./faults";
import { brokenReplacementRule } from "./policyChange";
import type { DelayParams, PendingChange } from "./nodeApi";
import type { KeySlot, PolicyView, Triplet } from "./signer/protocol";
import type { SignerClient } from "./signer/signerClient";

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

/** A key a change makes in this browser: its scheme and the seed it derives from. */
export type NewKey = Pick<ReplacementKey, "scheme" | "seed">;

/** Keep seeds separately, but group primary and backup slots into a single owner for the policy. */
export async function makeNewKeys(
  signer: SignerClient,
  scheme: string,
  count: number,
  backup = "",
): Promise<{ newKeys: NewKey[]; logicalKeys: PolicyView["keys"] }> {
  const newKeys: NewKey[] = [];
  const logicalKeys: PolicyView["keys"] = [];
  if (count === 0) return { newKeys, logicalKeys };
  const lengths = await Promise.all((backup ? [scheme, backup] : [scheme]).map(async name => ({
    scheme: name, length: await signer.seedLength(name),
  })));
  for (let index = 0; index < count; index++) {
    const slots: KeySlot[] = [];
    for (const { scheme, length } of lengths) {
      const seed = randomSeedHex(length);
      newKeys.push({ scheme, seed });
      slots.push((await signer.loadKey({ kind: "seed", scheme, seed })).keySlot);
    }
    logicalKeys.push({ slots });
  }
  return { newKeys, logicalKeys };
}

/**
 * The line a change that makes `count` new keys of `scheme` shows for them: they replace the
 * account's keys when `replaces`, and join them when not.
 */
export function newKeysLine(scheme: string, count: number, replaces: boolean, backup = ""): string {
  const keys = count === 1 ? `one new ${scheme} key` : `${count} new ${scheme} keys`;
  return `Keys · ${keys}${backup ? ` with ${backup} backup` : ""}, made in this browser${replaces ? "" : ", beside the keys in force"}`;
}

/** "the new key" or "the new keys", as `count` asks. */
export const theNewKeys = (count: number): string => (count === 1 ? "the new key" : "the new keys");

/**
 * `policy` with the logical keys in `added`, in place of its keys when `replaces` and
 * beside them when not, in the order the ledger requires: by first slot, which orders by scheme
 * tag, then by public key.
 */
export function withNewKeys(policy: PolicyView, added: PolicyView["keys"], replaces: boolean): PolicyView {
  const keys = [...(replaces ? [] : policy.keys), ...added];
  keys.sort(({ slots: [first] }, { slots: [second] }) => {
    // Every logical key has a first slot. Public keys of one scheme have one length, so their
    // lowercase hex orders as their bytes do.
    const [one, other] = [first!, second!];
    return one.schemeType - other.schemeType || (one.publicKey < other.publicKey ? -1 : one.publicKey > other.publicKey ? 1 : 0);
  });
  return { ...policy, keys };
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
