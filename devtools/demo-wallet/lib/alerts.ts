/**
 * A watchtower's alerts as the wallet sends and reads them: the rules the node checks an alert
 * by, in its order (the executor's `request_alert`), the faults the wallet can put in one with
 * its checks off, and what an active alert does to an account that follows the watchtower.
 *
 * Only the network's watchtowers raise alerts, and the owner signs one alone. An alert raises the
 * level: one at or below the active level is refused, and nothing lowers one; it expires its
 * level's step after it was first raised, on the network's time grid. While it is active, a
 * transfer of an account that follows the watchtower waits at least that step from its own
 * request, and a change of that account not yet due when the alert is raised, and due before the
 * alert expires, is held until it does.
 */

import { dueTime } from "./configChange";
import { formatDuration } from "./duration";
import { type Expectation, expectActionAnswer, refused } from "./faults";
import type { AccountAlert, DelayParams } from "./nodeApi";

/** Whether the network takes alerts from `address`: whether it is one of its watchtowers. */
export function isWatchtower(address: string, params: DelayParams): boolean {
  return params.watchtowers.some((each) => each.toLowerCase() === address.toLowerCase());
}

/** `alert` if it is active at `now` (a block timestamp, in seconds); `undefined` if expired or absent. */
export function activeAlert(alert: AccountAlert | undefined, now: number): AccountAlert | undefined {
  return alert !== undefined && now < alert.expiresAt ? alert : undefined;
}

/** The step of `level`, in seconds; `undefined` for a level that names no step of the network. */
export function stepSeconds(level: number, params: DelayParams): number | undefined {
  return level >= 1 ? params.alertDelaysSecs[level - 1] : undefined;
}

/**
 * When an alert raised to `level` at `now` expires, over `active`: one that rises while active
 * keeps the time it was first raised.
 */
export function expiryOf(level: number, now: number, active: AccountAlert | undefined, params: DelayParams): number | undefined {
  const step = stepSeconds(level, params);
  return step === undefined ? undefined : dueTime(active?.raisedAt ?? now, step, params.timeGridSecs);
}

/**
 * The longest step among `followed`, the alerts of the watchtowers an account follows, that are
 * active at `now`: the least its transfers wait from their request. `undefined` when none is.
 */
export function longestActiveStep(
  followed: readonly (AccountAlert | undefined)[],
  now: number,
  params: DelayParams,
): number | undefined {
  let longest: number | undefined;
  for (const alert of followed) {
    const active = activeAlert(alert, now);
    const step = active === undefined ? undefined : stepSeconds(active.level, params);
    if (step !== undefined && (longest === undefined || step > longest)) longest = step;
  }
  return longest;
}

/** A broken rule of an alert: the refusal the node gives it, and why, for a person. */
export interface BrokenAlertRule {
  refusal: string;
  text: string;
}

/** What an alert's rules read of the sender and the network. */
export interface AlertContext {
  address: string;
  /** The sender's alert, as its record holds it. */
  alert: AccountAlert | undefined;
  /** The time the node judges a submission at: the tip's timestamp, in seconds. */
  now: number;
  params: DelayParams;
}

/** The first rule an alert to `level` at `priority` breaks, in the node's order; `undefined` when it keeps them. */
export function brokenAlertRule(level: number, priority: string, context: AlertContext): BrokenAlertRule | undefined {
  const { params } = context;
  if (!isWatchtower(context.address, params)) {
    return { refusal: "WATCHTOWER_NOT_ON_WHITELIST", text: "The network takes alerts from its watchtowers alone, and this account is not one." };
  }
  const step = stepSeconds(level, params);
  if (step === undefined) {
    return {
      refusal: "ALERT_LEVEL_NAMES_NO_STEP",
      text: `An alert names a level from 1 to ${params.alertDelaysSecs.length}, one per step of the network's table.`,
    };
  }
  const active = activeAlert(context.alert, context.now);
  const activeStep = active === undefined ? undefined : stepSeconds(active.level, params);
  if (active !== undefined && activeStep !== undefined && step <= activeStep) {
    return {
      refusal: "ALERT_NOT_ABOVE_ACTIVE",
      text: `An alert at level ${active.level} is active: an alert only rises, and this one does not.`,
    };
  }
  if (BigInt(priority) > BigInt(params.maxAlertTip)) {
    return { refusal: "PRIORITY_ABOVE_CAP", text: `An alert gives the producer at most ${params.maxAlertTip} per unit of gas.` };
  }
  return undefined;
}

export type AlertFaultId =
  | "none"
  | "spentNonce"
  | "nonceAhead"
  | "levelNoStep"
  | "notAboveActive"
  | "priorityAboveCap"
  | "badSignature"
  | "truncated";

export interface AlertFault {
  id: AlertFaultId;
  label: string;
  detail: string;
}

export const ALERT_FAULTS: readonly AlertFault[] = [
  { id: "none", label: "No fault", detail: "The alert as you built it, sent even when a check would stop it." },
  { id: "spentNonce", label: "Spent nonce", detail: "The nonce before the account's." },
  { id: "nonceAhead", label: "Nonce ahead", detail: "The nonce after the account's." },
  { id: "levelNoStep", label: "Level 0", detail: "A level that names no step: level 0, which an alert cannot set." },
  { id: "notAboveActive", label: "Not above the active alert", detail: "The level of the alert that is active, again." },
  { id: "priorityAboveCap", label: "Priority above the cap", detail: "A priority 1 above the network's cap for an alert." },
  { id: "badSignature", label: "Broken signature", detail: "The last bit of the last signature flipped." },
  { id: "truncated", label: "Truncated bytes", detail: "The encoding without its last byte." },
];

/** Why `id` cannot apply now to an account at `nonce` whose alert is `active`; `undefined` when it can. */
export function alertFaultUnavailable(id: AlertFaultId, nonce: number, active: AccountAlert | undefined): string | undefined {
  switch (id) {
    case "spentNonce":
      return nonce === 0 ? "The account has sent nothing yet, so it has no spent nonce." : undefined;
    case "notAboveActive":
      return active === undefined ? "Needs an active alert of this account: raise one first, then this." : undefined;
    default:
      return undefined;
  }
}

/** An alert as the wallet signs it. */
export interface AlertDraft {
  nonce: number;
  priority: string;
  level: number;
}

/** `draft` with the fault `id` put in it; faults in the bytes leave it as it is. */
export function applyAlertFault(
  id: AlertFaultId,
  draft: AlertDraft,
  nonce: number,
  active: AccountAlert | undefined,
  params: DelayParams,
): AlertDraft {
  switch (id) {
    case "spentNonce":
      return { ...draft, nonce: Math.max(nonce - 1, 0) };
    case "nonceAhead":
      return { ...draft, nonce: nonce + 1 };
    case "levelNoStep":
      return { ...draft, level: 0 };
    case "notAboveActive":
      return { ...draft, level: active?.level ?? draft.level };
    case "priorityAboveCap":
      return { ...draft, priority: (BigInt(params.maxAlertTip) + 1n).toString() };
    default:
      return draft;
  }
}

/**
 * What the node should answer `draft` (as signed, with the fault `id`), sent by an account at
 * `nonce` in `context`, where `covered` says whether its balance covers the most the fee can be
 * and `hasPoolTx` whether the node holds a transaction of it in its pool.
 */
export function expectAlertAnswer(
  id: AlertFaultId,
  draft: AlertDraft,
  nonce: number,
  context: AlertContext,
  covered: boolean,
  hasPoolTx: boolean,
): Expectation {
  const broken = brokenAlertRule(draft.level, draft.priority, context);
  return expectActionAnswer({
    bytes: id === "truncated" ? "malformed" : id === "badSignature" ? "badSignature" : undefined,
    sentNonce: draft.nonce,
    accountNonce: nonce,
    rule: broken === undefined ? undefined : refused(broken.refusal, `Refused: ${broken.text}`),
    covered,
    balanceCovers: "the fee",
    hasPoolTx,
    // The wallet prices an alert at twice the base price, or 1: only its priority can be 0.
    outbidsNothing: BigInt(draft.priority) === 0n,
  });
}

/** A level and its step, for a person: "Level 2: 10 min". */
export function levelText(level: number, params: DelayParams): string {
  const step = stepSeconds(level, params);
  return step === undefined ? `Level ${level}` : `Level ${level}: ${formatDuration(step)}`;
}
