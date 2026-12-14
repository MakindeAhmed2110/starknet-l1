/**
 * A config change as the wallet builds one: the form's fields against the config in force, the
 * rules the node checks a change by, in its order (the executor's `request_change`), when the
 * change is due, and the faults the wallet can put in one with its checks off.
 *
 * Every change cancels the account's delayed transfers, and while it waits the node refuses the
 * account's transfers. A change that sets no field, the trivial change, does that and nothing
 * else: it is how an account cancels its waiting transfers. A change that waits is replaced by
 * the account's next one: by a change of a stronger signer set at once, by one of the same set
 * only once the spacing after it ends, and never by one of a weaker set.
 */

import { formatDuration } from "./duration";
import type { Expectation } from "./faults";
import { type DelayParams, MAX_WATCHTOWERS, type PendingChange, type TransferDelays } from "./nodeApi";
import { utcTime } from "./sentLog";
import type { ChangeView, DefinitionView, SignerSetName } from "./signer/protocol";

/** The fields the config form sets. */
export interface ConfigForm {
  transferDelaySeconds: number;
  ownerDelaySeconds: number;
  /** The watchtowers the account follows, `0x` hex, in any order. */
  watchtowers: string[];
}

/** The change that sets no field: it cancels the delayed transfers and changes nothing else. */
export const NO_CHANGE: ChangeView = {
  keyHashes: null,
  threshold: null,
  transferDelaySeconds: null,
  ownerDelaySeconds: null,
  recoveryDelay: null,
  watchtowers: null,
  guardian: null,
};

/** The form's fields as they stand in `definition`. */
export function formOf(definition: DefinitionView): ConfigForm {
  return {
    transferDelaySeconds: definition.transferDelaySeconds,
    ownerDelaySeconds: definition.ownerDelaySeconds,
    watchtowers: [...definition.watchtowers],
  };
}

/** Addresses in increasing order, as a definition holds them: `0x` and 64 lowercase digits sort as numbers do. */
function sorted(addresses: readonly string[]): string[] {
  return [...new Set(addresses.map((address) => address.toLowerCase()))].sort();
}

/** The change that takes `definition` to `form`: the fields that differ, and no other. */
export function changeFrom(definition: DefinitionView, form: ConfigForm): ChangeView {
  const watchtowers = sorted(form.watchtowers);
  const sameWatchtowers =
    watchtowers.length === definition.watchtowers.length &&
    watchtowers.every((address, index) => address === sorted(definition.watchtowers)[index]);
  return {
    ...NO_CHANGE,
    transferDelaySeconds:
      form.transferDelaySeconds === definition.transferDelaySeconds ? null : form.transferDelaySeconds,
    ownerDelaySeconds: form.ownerDelaySeconds === definition.ownerDelaySeconds ? null : form.ownerDelaySeconds,
    watchtowers: sameWatchtowers ? null : watchtowers,
  };
}

/** Whether `change` sets no field: the trivial change. */
export function isTrivial(change: ChangeView): boolean {
  return Object.values(change).every((value) => value === null);
}

/** `definition` with `change` applied. */
export function applyChange(definition: DefinitionView, change: ChangeView): DefinitionView {
  return {
    keyHashes: change.keyHashes ?? definition.keyHashes,
    threshold: change.threshold ?? definition.threshold,
    transferDelaySeconds: change.transferDelaySeconds ?? definition.transferDelaySeconds,
    ownerDelaySeconds: change.ownerDelaySeconds ?? definition.ownerDelaySeconds,
    recoveryDelaySeconds:
      change.recoveryDelay === null
        ? definition.recoveryDelaySeconds
        : change.recoveryDelay === "never"
          ? null
          : change.recoveryDelay.after,
    watchtowers: change.watchtowers ?? definition.watchtowers,
    guardian: change.guardian === null ? definition.guardian : change.guardian === "clear" ? null : change.guardian.set,
  };
}

/** What `change` does, one line per field, for a person; `labelOf` names an address. */
export function describeChange(change: ChangeView, labelOf: (address: string) => string): string[] {
  if (isTrivial(change)) {
    return ["Cancels the account's delayed transfers, and changes nothing else"];
  }
  const lines: string[] = [];
  if (change.keyHashes !== null) {
    lines.push(`Keys: ${change.keyHashes.length === 1 ? "1 key" : `${change.keyHashes.length} keys`}`);
  }
  if (change.threshold !== null) lines.push(`Threshold: ${change.threshold}`);
  if (change.transferDelaySeconds !== null) {
    lines.push(`Transfer delay: ${delayText(change.transferDelaySeconds)}`);
  }
  if (change.ownerDelaySeconds !== null) lines.push(`Owner delay: ${delayText(change.ownerDelaySeconds)}`);
  if (change.recoveryDelay !== null) {
    lines.push(
      change.recoveryDelay === "never"
        ? "Recovery: off"
        : `Recovery delay: ${delayText(change.recoveryDelay.after)}`,
    );
  }
  if (change.watchtowers !== null) {
    lines.push(
      change.watchtowers.length === 0 ? "Watchtowers: none" : `Watchtowers: ${change.watchtowers.map(labelOf).join(", ")}`,
    );
  }
  if (change.guardian !== null) {
    lines.push(change.guardian === "clear" ? "Guardian: none" : `Guardian: ${labelOf(change.guardian.set)}`);
  }
  return lines;
}

/** A delay for a person: "none" for 0, otherwise its length. */
export function delayText(seconds: number): string {
  return seconds === 0 ? "none" : formatDuration(seconds);
}

/**
 * How long a change that `signerSet` signs waits under `definition`, in seconds: both sign, the
 * transfer delay; the owner alone, the owner delay; the guardian alone, the recovery delay, or
 * `undefined` when the guardian alone changes nothing (`ledger_core::change_delay_seconds`).
 */
export function changeDelaySeconds(definition: DefinitionView, signerSet: SignerSetName): number | undefined {
  switch (signerSet) {
    case "both":
      return definition.transferDelaySeconds;
    case "owner":
      return definition.ownerDelaySeconds;
    case "guardian":
      return definition.recoveryDelaySeconds ?? undefined;
  }
}

/**
 * The first block timestamp at which something requested at `requestedAt` and waiting
 * `delaySeconds` is due: the sum rounded up to a multiple of the grid, or the request's own time
 * for no delay (`ledger_core::TimeGrid::due`).
 */
export function dueTime(requestedAt: number, delaySeconds: number, gridSeconds: number): number {
  if (delaySeconds === 0) return requestedAt;
  const sum = requestedAt + delaySeconds;
  return Math.ceil(sum / gridSeconds) * gridSeconds;
}

/** The first block timestamp at which a change of `pending`'s own signer set may replace it. */
export function spacingEnd(pending: PendingChange, transferDelays: TransferDelays, params: DelayParams): number {
  return dueTime(pending.requestedAt, transferDelays.minSecs, params.timeGridSecs);
}

const STRENGTH: Record<SignerSetName, number> = { guardian: 1, owner: 2, both: 3 };

/** What a change rule reads of the account and the network. */
export interface ChangeContext {
  /** The account's address. */
  address: string;
  /** The config in force, the one the change applies to. */
  definition: DefinitionView;
  /** The change the account requested last, if it is not due: the one this change replaces. */
  pendingNotDue: PendingChange | undefined;
  /** The time the node judges a submission at: the tip's timestamp, in seconds. */
  now: number;
  transferDelays: TransferDelays;
  params: DelayParams;
}

/** A broken rule of a change: the refusal the node gives it, and why, for a person. */
export interface BrokenRule {
  refusal: string;
  text: string;
}

/** Two durations for a person, in seconds when their rounded forms would read the same. */
function twoDurations(first: number, second: number): [string, string] {
  const [firstText, secondText] = [formatDuration(first), formatDuration(second)];
  return firstText === secondText ? [`${first} s`, `${second} s`] : [firstText, secondText];
}

/**
 * The first rule of a config change that `change`, signed by `signerSet` at `priority`, breaks,
 * in the node's order; `undefined` when it keeps them all. The balance is the caller's.
 */
export function brokenChangeRule(
  change: ChangeView,
  signerSet: SignerSetName,
  priority: string,
  context: ChangeContext,
): BrokenRule | undefined {
  const changed = applyChange(context.definition, change);
  const { transferDelays, params } = context;
  const delay = (text: string): BrokenRule => ({ refusal: "RULE_NOT_MET", text });
  // The definition's own order of delays, which the node checks before the network's bounds.
  if (changed.transferDelaySeconds > changed.ownerDelaySeconds) {
    const [transfer, owner] = twoDurations(changed.transferDelaySeconds, changed.ownerDelaySeconds);
    return delay(`The transfer delay, ${transfer}, may not exceed the owner delay, ${owner}.`);
  }
  if (changed.recoveryDelaySeconds !== null && changed.recoveryDelaySeconds < changed.ownerDelaySeconds) {
    const [owner, recovery] = twoDurations(changed.ownerDelaySeconds, changed.recoveryDelaySeconds);
    return delay(`The owner delay, ${owner}, may not exceed the recovery delay, ${recovery}.`);
  }
  // Then the definition's own bound on its watchtowers, before the network's bounds.
  if (changed.watchtowers.length > MAX_WATCHTOWERS) {
    return delay(`A config follows at most ${MAX_WATCHTOWERS} watchtowers; this one names ${changed.watchtowers.length}.`);
  }
  if (changed.guardian !== null && changed.transferDelaySeconds < transferDelays.minSecs) {
    return delay(
      `An account with a guardian waits at least ${formatDuration(transferDelays.minSecs)} for its transfers, the network's shortest transfer delay.`,
    );
  }
  if (changed.transferDelaySeconds > transferDelays.maxSecs) {
    return delay(`The network's longest transfer delay is ${formatDuration(transferDelays.maxSecs)}.`);
  }
  if (changed.ownerDelaySeconds > params.maxOwnerDelaySecs) {
    return delay(`The network's longest owner delay is ${formatDuration(params.maxOwnerDelaySecs)}.`);
  }
  if (changed.recoveryDelaySeconds !== null && changed.recoveryDelaySeconds > params.maxRecoveryDelaySecs) {
    return delay(`The network's longest recovery delay is ${formatDuration(params.maxRecoveryDelaySecs)}.`);
  }
  const address = context.address.toLowerCase();
  if (changed.guardian?.toLowerCase() === address || changed.watchtowers.some((each) => each.toLowerCase() === address)) {
    return { refusal: "CONFIG_NAMES_ITSELF", text: "A config cannot name its own account as its guardian or a watchtower." };
  }
  const whitelist = new Set(params.watchtowers.map((each) => each.toLowerCase()));
  const unlisted = changed.watchtowers.find((each) => !whitelist.has(each.toLowerCase()));
  if (unlisted !== undefined) {
    return {
      refusal: "WATCHTOWER_NOT_ON_WHITELIST",
      text: "A config may name only the network's watchtowers, and one it names is not among them.",
    };
  }
  const pending = context.pendingNotDue;
  if (pending !== undefined) {
    if (STRENGTH[signerSet] < STRENGTH[pending.signerSet]) {
      return {
        refusal: "CHANGE_WEAKER_THAN_PENDING",
        text: `The change that waits was signed by ${signerSetText(pending.signerSet)}: only a change they sign, or a stronger set, replaces it.`,
      };
    }
    const end = spacingEnd(pending, transferDelays, params);
    if (signerSet === pending.signerSet && context.now < end) {
      return {
        refusal: "CHANGE_INSIDE_SPACING",
        text: `A change of the same signers replaces the one that waits only from ${utcTime(end)}, the network's shortest transfer delay after it was requested.`,
      };
    }
  }
  if (BigInt(priority) > BigInt(params.maxConfigChangeTip)) {
    return {
      refusal: "PRIORITY_ABOVE_CAP",
      text: `A config change gives the producer at most ${params.maxConfigChangeTip} per unit of gas.`,
    };
  }
  return undefined;
}

/** Who a signer set is, for a person. */
export function signerSetText(signerSet: SignerSetName): string {
  switch (signerSet) {
    case "owner":
      return "the owner alone";
    case "both":
      return "the owner and the guardian";
    case "guardian":
      return "the guardian alone";
  }
}

export type ChangeFaultId =
  | "none"
  | "spentNonce"
  | "nonceAhead"
  | "transferDelayTooLong"
  | "namesItself"
  | "watchtowerNotListed"
  | "weakerThanPending"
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
  {
    id: "transferDelayTooLong",
    label: "Transfer delay too long",
    detail:
      "The network's longest transfer delay plus a second, with the owner and recovery delays raised to it if below.",
  },
  { id: "namesItself", label: "Names itself", detail: "The account among its own watchtowers." },
  {
    id: "watchtowerNotListed",
    label: "Watchtower not on the list",
    detail: "A watchtower the network does not list: address 0x…01, which no key holds.",
  },
  {
    id: "weakerThanPending",
    label: "Weaker than the change that waits",
    detail: "Signed by the owner alone, while a change the owner and the guardian signed waits.",
  },
  {
    id: "insideSpacing",
    label: "Inside the spacing",
    detail: "Signed by the same signers as the change that waits, before the spacing after it ends.",
  },
  { id: "priorityAboveCap", label: "Priority above the cap", detail: "A priority 1 above the network's cap for a change." },
  { id: "badSignature", label: "Broken signature", detail: "The last bit of the last signature flipped." },
  { id: "truncated", label: "Truncated bytes", detail: "The encoding without its last byte." },
];

/** An address no key holds and no network lists as a watchtower. */
export const UNLISTED_WATCHTOWER = `0x${"0".repeat(63)}1`;

/** What a change fault reads of the account. */
export interface ChangeFaultContext {
  nonce: number;
  /** The change the account requested last, if it is not due. */
  pendingNotDue: PendingChange | undefined;
  /**
   * Whether a change of `pendingNotDue`'s signers would be inside its spacing now
   * ([`spacingEnd`]); false when no change waits.
   */
  insideSpacing: boolean;
}

/** Why `id` cannot apply to a change now; `undefined` when it can. */
export function changeFaultUnavailable(id: ChangeFaultId, context: ChangeFaultContext): string | undefined {
  switch (id) {
    case "spentNonce":
      return context.nonce === 0 ? "The account has sent nothing yet, so it has no spent nonce." : undefined;
    case "weakerThanPending":
      return context.pendingNotDue?.signerSet === "both"
        ? undefined
        : "Needs a change the owner and the guardian signed that waits: send one from an account with a guardian first.";
    case "insideSpacing":
      if (context.pendingNotDue === undefined) return "Needs a change that waits: send one with a delay first, then this.";
      // The fault signs with the waiting change's signers: the guardian's alone is a recovery,
      // which this sheet does not sign.
      if (context.pendingNotDue.signerSet === "guardian") {
        return "The change that waits is the guardian's alone, a recovery: this sheet signs only the owner's changes.";
      }
      return context.insideSpacing
        ? undefined
        : "The change that waits is past its spacing: a change of the same signers replaces it now.";
    default:
      return undefined;
  }
}

/** A change as the wallet signs it. */
export interface ChangeDraft {
  nonce: number;
  priority: string;
  signerSet: SignerSetName;
  change: ChangeView;
}

/**
 * `draft` with the fault `id` put in it, for an account at `context` on a network of `params`;
 * faults in the bytes leave it as it is.
 */
export function applyChangeFault(
  id: ChangeFaultId,
  draft: ChangeDraft,
  context: Pick<ChangeFaultContext, "nonce" | "pendingNotDue"> & { address: string; definition: DefinitionView },
  transferDelays: TransferDelays,
  params: DelayParams,
): ChangeDraft {
  const watchtowers = draft.change.watchtowers ?? context.definition.watchtowers;
  switch (id) {
    case "spentNonce":
      return { ...draft, nonce: Math.max(context.nonce - 1, 0) };
    case "nonceAhead":
      return { ...draft, nonce: context.nonce + 1 };
    case "transferDelayTooLong": {
      // The owner delay rises with it, and the recovery delay with the owner's, so the refusal
      // is the network's bound and not the definition's order of delays.
      const tooLong = transferDelays.maxSecs + 1;
      const changed = applyChange(context.definition, draft.change);
      return {
        ...draft,
        change: {
          ...draft.change,
          transferDelaySeconds: tooLong,
          ...(changed.ownerDelaySeconds < tooLong ? { ownerDelaySeconds: tooLong } : {}),
          ...(changed.recoveryDelaySeconds !== null && changed.recoveryDelaySeconds < tooLong
            ? { recoveryDelay: { after: tooLong } }
            : {}),
        },
      };
    }
    // These two add a watchtower in place of the last when the list is full, so the change
    // still names at most MAX_WATCHTOWERS and the refusal is the fault's.
    case "namesItself":
      return { ...draft, change: { ...draft.change, watchtowers: sorted([...withRoom(watchtowers), context.address]) } };
    case "watchtowerNotListed":
      return { ...draft, change: { ...draft.change, watchtowers: sorted([...withRoom(watchtowers), UNLISTED_WATCHTOWER]) } };
    case "weakerThanPending":
      return { ...draft, signerSet: "owner" };
    case "insideSpacing":
      return { ...draft, signerSet: context.pendingNotDue?.signerSet ?? draft.signerSet };
    case "priorityAboveCap":
      return { ...draft, priority: (BigInt(params.maxConfigChangeTip) + 1n).toString() };
    default:
      return draft;
  }
}

const refused = (name: string, text: string): Expectation => ({ accepts: false, refusals: [name], text });

/**
 * What the node should answer `draft` (as signed, with the fault `id`), sent by an account at
 * `context`, where `covered` says whether its balance covers the most the fee can be and
 * `hasPoolTx` whether the node holds a transaction of it in its pool.
 */
export function expectChangeAnswer(
  id: ChangeFaultId,
  draft: ChangeDraft,
  context: ChangeContext & { nonce: number; hasGuardian: boolean },
  covered: boolean,
  hasPoolTx: boolean,
): Expectation {
  if (id === "truncated") return refused("MALFORMED_TRANSACTION", "Refused: the bytes do not decode.");
  if (id === "badSignature") return refused("INVALID_SIGNATURE", "Refused: the signature does not verify.");
  if (draft.nonce < context.nonce) return refused("NONCE_EXPIRED", "Refused: the account already used this nonce.");
  if (draft.nonce > context.nonce) return refused("NONCE_AHEAD", "Refused: the nonce is ahead of the account's.");
  if (draft.signerSet === "both" && !context.hasGuardian) {
    return refused("SIGNER_SET_NOT_ALLOWED", "Refused: an account without a guardian has no one to co-sign.");
  }
  const broken = brokenChangeRule(draft.change, draft.signerSet, draft.priority, context);
  if (broken !== undefined) return refused(broken.refusal, `Refused: ${broken.text}`);
  if (!covered) return refused("BALANCE_NOT_COVERED", "Refused: the balance does not cover the fee.");
  if (hasPoolTx) {
    return {
      accepts: true,
      refusals: ["MARGIN_NOT_MET"],
      text: "Replaces the account's pool transaction if both its prices beat it by the node's margin; refused with MARGIN_NOT_MET if not.",
    };
  }
  return { accepts: true, refusals: [], text: "Accepted." };
}

/** `watchtowers` with room for one more: all of them, or the first `MAX_WATCHTOWERS - 1`. */
function withRoom(watchtowers: string[]): string[] {
  return watchtowers.slice(0, MAX_WATCHTOWERS - 1);
}
