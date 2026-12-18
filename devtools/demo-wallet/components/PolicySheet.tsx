"use client";

import { errorText } from "@/lib/errorText";
import { useEffect, useRef, useState } from "react";

import {
  type ActiveAccount,
  type KeyRef,
  type ReplacementKey,
  fundedKeyRef,
  randomSeedHex,
  submitKeepingKey,
  withSender,
} from "@/lib/accounts";
import { isRecoveryRow, withRecoveryRow, newKeyLine, withOneKey } from "@/lib/recovery";
import { SchemeSelect } from "./SchemeSelect";
import { formatAmount, offeredPriceAtLeast } from "@/lib/amounts";
import {
  CHANGE_FAULTS,
  type ChangeContext,
  type ChangeDraft,
  type ChangeFaultId,
  applyChangeFault,
  brokenChangeRule,
  changeFaultUnavailable,
  changeFrom,
  describeChange,
  describeRule,
  sameRules,
  delayText,
  expectChangeAnswer,
  formOf,
} from "@/lib/policyChange";
import { DELAY_SECONDS, formatDuration } from "@/lib/duration";
import { type Expectation, pendingStop, tamperRaw } from "@/lib/faults";
import { type AccountState, type DelayParams, MAX_TRIPLETS, type NodeApi, withOwnerKey } from "@/lib/nodeApi";
import { type SentTransaction, describeSent, utcTime } from "@/lib/sentLog";
import type { ActionPreview, ActionRequest, PolicyView } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

import { Icon, MiniButton, type IconName } from "./Icons";
import { CopyFull } from "./Copy";
import { RuleList, type RuleEdit, type RuleKind } from "./RuleList";
import { Watchtowers } from "./Watchtowers";
import { FaultPicker } from "./FaultPicker";
import { NodeAnswer } from "./NodeAnswer";

interface PolicySheetProps {
  api: NodeApi;
  signer: SignerClient;
  networkId: number;
  /** The account's scheme, which a new key is of unless another is picked. */
  scheme: string;
  /** The schemes the network accepts, which a new key may be of. */
  schemes: string[];
  timestamp: number;
  watcherChoices: string[];
  numFundedAccounts: number;
  delayParams: DelayParams;
  /** The account whose policy changes. */
  me: ActiveAccount;
  /** The account as last read. */
  myAccount: AccountState;
  /** A submission from this wallet still awaiting inclusion for this account. */
  submission?: Pick<SentTransaction, "nonce" | "status"> | undefined;
  nextBasePrice: string;
  /** Whether the wallet's checks are off: it then sends what it would stop, with a fault if one is picked. */
  checksOff: boolean;
  /** How the wallet names an address: "Account 504", or its short form. */
  labelOf: (address: string) => string;
  onClose: () => void;
  onSent: (sent: SentTransaction) => void;
  /** Keeps a key this change makes at once, before it is submitted: as `RecoverSheet`'s. */
  onKeepReplacementKey: (key: ReplacementKey) => void;
  /** Marks a key `onKeepReplacementKey` kept as refused, once its change was refused. */
  onDropReplacementKey: (key: ReplacementKey) => void;
}

type Section = "Rules" | "Watchtowers" | "Security" | "Cancel transfers";
const sections: [Section, IconName][] = [
  ["Rules", "layers"],
  ["Watchtowers", "eye"],
  ["Security", "lock"],
  ["Cancel transfers", "undo"],
];

interface Review {
  draft: ChangeDraft;
  before: PolicyView;
  cancelOnly: boolean;
  lines: string[];
  /** How long it waits, in seconds, under the policy in force. */
  delaySeconds: number;
  /** The head's timestamp when it was reviewed: the earliest its block can be stamped. */
  now: number;
  /** Whether it replaces a change that waits. */
  replaces: boolean;
  preview: ActionPreview;
  fault: ChangeFaultId;
  expectation: Expectation | undefined;
  warnings: string[];
  /** The request reviewed, which Confirm signs: its price is the one the preview shows. */
  request: ActionRequest;
  /**
   * The key the request was built for, which Confirm signs with: the account's key may change
   * before Confirm, as when a recovery comes into force, and the request names its sender for it.
   */
  key: KeyRef;
  /** The scheme of `key`, which the review and the sent line name. */
  signingScheme: string;
  /** The key the change makes the account's one key, for a key rotation. */
  newKey: { scheme: string; seed: string } | undefined;
}

type Step =
  | { kind: "form"; error: string | undefined; busy: boolean }
  | { kind: "review"; review: Review }
  | { kind: "signing"; review: Review }
  | {
      kind: "done";
      sent: SentTransaction;
      expectation: Expectation | undefined;
      newKey: boolean;
      signingScheme: string;
    };

/** Re-submit the active policy to cancel transfers without editing any rule. */
export function PolicySheet(props: PolicySheetProps) {
  const policyState = props.myAccount.policyState;
  const inForce = withOwnerKey(policyState.inForce, props.me.keySlot);
  const [section, setSection] = useState<Section>("Rules");
  const [kind, setKind] = useState<RuleKind>("transferTriplets");
  const [editing, setEditing] = useState<RuleEdit>();
  const [info, setInfo] = useState(false);
  const [query, setQuery] = useState("");
  const [labels, setLabels] = useState<Record<string, string>>({});
  const labelOf = (address: string) => labels[address] ?? props.labelOf(address);
  async function resolveIndex(i: number) {
    const { address } = await props.signer.loadKey(fundedKeyRef(props.networkId, props.schemes, i));
    setLabels((previous) => ({ ...previous, [address]: "Account " + i }));
    return address;
  }
  const mode = section === "Cancel transfers" ? "cancel" : "change";
  const defaultIndex = Math.max(
    0,
    inForce.changePolicyTriplets.findIndex((row) => row.ownerThreshold === 1),
  );
  const [form, setForm] = useState(() => formOf(inForce));
  const [rotate, setRotate] = useState(false);
  const [newScheme, setNewScheme] = useState(props.scheme);
  const [index, setIndex] = useState(defaultIndex);
  const [step, setStep] = useState<Step>({ kind: "form", error: undefined, busy: false });
  const [pickedFault, setFault] = useState<ChangeFaultId>("none");
  const fault = props.checksOff ? pickedFault : "none";
  const seededFrom = useRef(JSON.stringify(inForce));
  useEffect(() => {
    const seed = JSON.stringify(inForce);
    if (seed === seededFrom.current) return;
    seededFrom.current = seed;
    setForm(formOf(inForce));
    setIndex(defaultIndex);
    setEditing(undefined);
    setRotate(false);
    setQuery("");
  }, [inForce, defaultIndex]);
  const policy = inForce;
  const edited = mode === "cancel" ? policy : changeFrom(policy, form);
  const faultContext: ChangeContext = {
    address: props.me.address,
    nonce: props.myAccount.nonce,
    policy,
    pending: policyState.pendingChange,
    now: props.timestamp,
    params: props.delayParams,
  };
  const recovery = form.changePolicyTriplets.some(isRecoveryRow);
  const locked = recovery
    ? form.changePolicyTriplets.every(isRecoveryRow)
    : policy.guardian === null || form.changePolicyTriplets.length >= MAX_TRIPLETS;
  const guardian = policy.guardian === null ? null : props.labelOf(policy.guardian);
  const recoveryHint =
    guardian === null
      ? "Needs a guardian, which this account does not have."
      : locked
        ? recovery
          ? "Add an owner rule before removing guardian recovery."
          : "Free a policy rule slot to enable recovery."
        : recovery
          ? `${guardian} can replace keys alone. Recovery delay is ${form.changePolicyTriplets
              .filter(isRecoveryRow)
              .map((row) => delayText(row.delay))
              .join(", ")}. Turning this off removes all guardian-only policy rules.`
          : policy.changePolicyTriplets.some(isRecoveryRow)
            ? "This change removes the recovery rule."
            : `Let ${guardian} replace keys alone. Adds a policy rule with the first rule’s delay.`;
  const changes = [
    !sameRules(edited.transferTriplets, policy.transferTriplets),
    !sameRules(edited.changePolicyTriplets, policy.changePolicyTriplets),
    edited.watchers.join() !== policy.watchers.join(),
    edited.thresholdAsWatcher !== policy.thresholdAsWatcher,
    rotate,
  ].filter(Boolean).length;
  const incomplete = mode === "change" && !!query.trim();
  const rotationConflict =
    mode === "change" &&
    rotate &&
    ([...form.transferTriplets, ...form.changePolicyTriplets].some((row) => row.ownerThreshold > 1) ||
      (edited.thresholdAsGuardian ?? 0) > 1 ||
      (edited.thresholdAsWatcher ?? 0) > 1);
  function navigate(next: Section) {
    setSection(next);
    setInfo(false);
    setStep({ kind: "form", error: undefined, busy: false });
  }

  async function review() {
    const fail = (error: string) => setStep({ kind: "form", error, busy: false });
    setStep({ kind: "form", error: undefined, busy: true });
    const warnings: string[] = [];
    try {
      const [mine, { timestamp: now }] = await Promise.all([props.api.account(props.me.address), props.api.head()]);
      const current = mine.policyState;
      if (JSON.stringify(withOwnerKey(current.inForce, props.me.keySlot)) !== JSON.stringify(policy)) {
        return fail("The policy changed. Reopen Policy to review the current rules.");
      }
      const hasPending = props.submission?.nonce === mine.nonce;
      const pendingError = pendingStop(hasPending, props.checksOff || props.submission?.status !== undefined, warnings);
      if (pendingError !== undefined) return fail(pendingError);
      // A rotation's key is made at Review, so the preview signs over the policy that names it.
      const newKey =
        mode === "change" && rotate
          ? { scheme: newScheme, seed: randomSeedHex(await props.signer.seedLength(newScheme)) }
          : undefined;
      const proposedPolicy =
        newKey === undefined
          ? edited
          : withOneKey(edited, (await props.signer.loadKey({ kind: "seed", ...newKey })).keySlot);
      if (mode === "change" && changes === 0) {
        const text = "Nothing differs from the policy in force. To cancel the waiting transfers, pick that instead.";
        if (!props.checksOff) return fail(text);
        warnings.push(text);
      }
      const pending = current.pendingChange;
      const context: ChangeContext = { ...faultContext, now, pending, nonce: mine.nonce };
      const unavailable = changeFaultUnavailable(fault, context);
      if (unavailable) return fail(unavailable);
      const row = policy.changePolicyTriplets[index]!;
      const draft = applyChangeFault(
        fault,
        {
          nonce: mine.nonce,
          priority: "1",
          signingMode: row.guardianRequired ? "both" : "owner",
          tripletIndex: index,
          proposedPolicy,
        },
        context,
      );
      const broken = brokenChangeRule(draft, context);
      if (broken) {
        if (!props.checksOff) return fail(broken.text);
        warnings.push(broken.text);
      }
      if (draft.signingMode === "both" && (!props.me.guardian?.key || props.me.guardian.address !== policy.guardian)) {
        return fail("This wallet cannot co-sign with the configured guardian.");
      }
      const request = withSender(props.me, actionOf(draft, props.networkId, props.nextBasePrice));
      const preview = await props.signer.previewAction(props.me.key, request, {
        policy,
        basePrice: props.nextBasePrice,
        balance: mine.balance,
      });
      setStep({
        kind: "review",
        review: {
          draft,
          before: policy,
          cancelOnly: mode === "cancel",
          lines: [
            ...describeChange(draft.proposedPolicy, labelOf),
            ...(newKey === undefined ? [] : [newKeyLine(newKey.scheme)]),
          ],
          delaySeconds: DELAY_SECONDS[policy.changePolicyTriplets[draft.tripletIndex]?.delay ?? 0]!,
          now,
          replaces: pending !== undefined,
          preview,
          fault,
          expectation: props.checksOff
            ? expectChangeAnswer(fault, draft, context, preview.balanceAfter !== null, hasPending)
            : undefined,
          warnings,
          request,
          key: props.me.key,
          signingScheme: props.scheme,
          newKey,
        },
      });
    } catch (error) {
      fail(errorText(error));
    }
  }

  async function confirm(review: Review) {
    setStep({ kind: "signing", review });
    try {
      const signed = await props.signer.signAction(
        review.key,
        review.request,
        review.draft.signingMode === "both" ? props.me.guardian?.key : undefined,
      );
      const sentAt = Date.now();
      const submit = () => props.api.submitSigned(tamperRaw(review.fault, signed.raw), signed.hash);
      const answer =
        review.newKey === undefined
          ? await submit()
          : await submitKeepingKey(
              submit,
              { address: props.me.address, ...review.newKey, createdAt: sentAt },
              props.onKeepReplacementKey,
              props.onDropReplacementKey,
            );
      const sent: SentTransaction = {
        kind: "change",
        hash: signed.hash,
        fromLabel: props.me.label,
        from: props.me.address,
        nonce: review.draft.nonce,
        transfers: [],
        amount: "0",
        gas: review.preview.gas,
        maxFee: review.preview.maxFee,
        sentAt,
        signingMs: Math.round(signed.signingMs),
        answer,
        status: undefined,
        change: review.lines,
        fault: review.fault === "none" ? undefined : CHANGE_FAULTS.find((each) => each.id === review.fault)?.label,
        ...(review.draft.signingMode === "both" ? { coSignedBy: props.me.guardian?.label } : {}),
      };
      props.onSent(sent);
      setStep({
        kind: "done",
        sent,
        expectation: review.expectation,
        newKey: review.newKey !== undefined,
        signingScheme: review.signingScheme,
      });
    } catch (error) {
      setStep({ kind: "form", error: errorText(error), busy: false });
    }
  }

  return (
    <Frame editing={step.kind === "form"}>
      {step.kind === "form" && (
        <div className="policy-form" inert={step.busy} aria-busy={step.busy}>
          <header className="policy-heading">
            <div className="title-line">
              <div className="policy-mark">
                <Icon name="shield" size={22} />
              </div>
              <div>
                <h2 id="policy-title">Account policy</h2>
                <div className="byline">
                  <span>{props.me.label}</span>
                  <span className="separator" />
                  <button type="button" aria-expanded={info} onClick={() => setInfo(!info)}>
                    Current policy <Icon name="down" size={14} />
                  </button>
                </div>
              </div>
            </div>
            <MiniButton name="x" label="Close policy" onClick={props.onClose} />
          </header>
          {info && (
            <div className="policy-info">
              <dl className="detail-list">
                <div>
                  <dt>Transfers</dt>
                  <dd>{policy.transferTriplets.map(describeRule).join(", ")}</dd>
                </div>
                <div>
                  <dt>Policy changes</dt>
                  <dd>{policy.changePolicyTriplets.map(describeRule).join(", ")}</dd>
                </div>
                <div>
                  <dt>Guardian</dt>
                  <dd>{guardian ?? "None"}</dd>
                </div>
                <div>
                  <dt>Watchtowers</dt>
                  <dd>{policy.watchers.map(props.labelOf).join(", ") || "None"}</dd>
                </div>
                <div>
                  <dt>Send alerts</dt>
                  <dd>{policy.thresholdAsWatcher === null ? "Off" : "On"}</dd>
                </div>
              </dl>
            </div>
          )}
          {policyState.pendingChange !== undefined && (
            <PendingNote pending={policyState.pendingChange} labelOf={props.labelOf} />
          )}
          <div className="policy-main">
            <nav aria-label="Policy settings" className="settings-nav">
              {sections.map(([label, icon]) => (
                <button
                  type="button"
                  key={label}
                  disabled={!!editing}
                  className={label === "Cancel transfers" ? "cancel-nav" : undefined}
                  title={label}
                  aria-label={label}
                  onClick={() => navigate(label)}
                  aria-pressed={section === label}
                >
                  <Icon name={icon} size={18} />
                  {label}
                </button>
              ))}
            </nav>
            <div className="policy-content">
              {section === "Rules" && (
                <RuleList
                  groups={form}
                  kind={kind}
                  setKind={setKind}
                  guardian={guardian}
                  ownerCount={policy.keys.length}
                  editing={editing}
                  setEditing={setEditing}
                  onChange={setForm}
                />
              )}
              {section === "Watchtowers" && (
                <Watchtowers
                  key={JSON.stringify(policy)}
                  watchers={form.watchers}
                  onChange={(watchers) => setForm({ ...form, watchers })}
                  query={query}
                  setQuery={setQuery}
                  suggestions={props.watcherChoices}
                  labelOf={labelOf}
                  numFundedAccounts={props.numFundedAccounts}
                  resolveIndex={resolveIndex}
                />
              )}
              {section === "Security" && (
                <>
                  <h3>Security</h3>
                  <div className="security">
                    <label className="security-row">
                      <span>
                        <strong>Send alerts</strong>
                        <span className="hint">Let this account send watchtower alerts.</span>
                      </span>
                      <input
                        type="checkbox"
                        role="switch"
                        aria-label="Send alerts"
                        checked={form.alerts}
                        onChange={(e) => setForm({ ...form, alerts: e.target.checked })}
                      />
                    </label>
                    <label className="security-row">
                      <span>
                        <strong>Replace signing key</strong>
                        <span className="hint">
                          Create a key in this browser. The address stays the same. The wallet switches keys when the
                          change takes effect.
                        </span>
                      </span>
                      <input
                        type="checkbox"
                        role="switch"
                        aria-label="Replace signing key"
                        checked={rotate}
                        onChange={(e) => setRotate(e.target.checked)}
                      />
                    </label>
                    {rotate && props.schemes.length > 1 && (
                      <SchemeSelect
                        id="policy-new-scheme"
                        label="Scheme of the new key"
                        schemes={props.schemes}
                        value={newScheme}
                        onChange={setNewScheme}
                      />
                    )}
                    <label className="security-row">
                      <span>
                        <strong>Guardian recovery</strong>
                        <span className="hint">{recoveryHint}</span>
                      </span>
                      <input
                        type="checkbox"
                        role="switch"
                        aria-label="Guardian recovery"
                        disabled={locked}
                        checked={recovery}
                        onChange={(e) =>
                          setForm({
                            ...form,
                            changePolicyTriplets: withRecoveryRow(
                              edited,
                              e.target.checked,
                              form.changePolicyTriplets[0]!.delay,
                            ).changePolicyTriplets,
                          })
                        }
                      />
                    </label>
                  </div>
                </>
              )}
              {mode === "cancel" && (
                <div className="cancel-only">
                  <h3>Cancel waiting transfers</h3>
                  <p>
                    Submit the current policy again to cancel all transfers waiting for release. Your policy and
                    watchtowers stay the same.
                  </p>
                  <p className="hint">Your draft changes won’t be included.</p>
                </div>
              )}
              {!editing && (
                <>
                  {policy.changePolicyTriplets.length > 1 && (
                    <div className="field">
                      <label htmlFor="authorize-change">Authorize this change</label>
                      <select id="authorize-change" value={index} onChange={(e) => setIndex(Number(e.target.value))}>
                        {policy.changePolicyTriplets.map((row, i) => (
                          <option key={i} value={i} disabled={row.ownerThreshold !== 1}>
                            {i + 1} · {describeRule(row)}
                          </option>
                        ))}
                      </select>
                    </div>
                  )}
                  {props.checksOff && (
                    <details className="dev-options">
                      <summary>Checks off · Test faults</summary>
                      <FaultPicker
                        faults={CHANGE_FAULTS}
                        fault={pickedFault}
                        unavailable={(id) => changeFaultUnavailable(id, faultContext)}
                        onChange={setFault}
                      />
                    </details>
                  )}
                  {incomplete && (
                    <p className="hint pending-address">
                      {section === "Watchtowers" ? (
                        "Add or clear the address before review."
                      ) : (
                        <button className="btn link" onClick={() => navigate("Watchtowers")}>
                          Finish adding the watchtower
                        </button>
                      )}
                    </p>
                  )}
                  {rotationConflict && (
                    <p className="error">A single replacement key cannot meet a threshold above one.</p>
                  )}
                  {mode === "change" && !form.changePolicyTriplets.some((row) => row.ownerThreshold === 1) && (
                    <p className="note warn">
                      With these rules this wallet cannot sign future policy changes as the owner.
                    </p>
                  )}
                  {step.error !== undefined && (
                    <p className="error" role="alert">
                      {step.error}
                    </p>
                  )}
                </>
              )}
            </div>
          </div>
          {!editing && (
            <footer className="sheet-actions">
              {mode === "change" && (
                <span className="hint draft-count">
                  {changes || "No"} {changes === 1 ? "change" : "changes"}
                </span>
              )}
              <button className="btn" onClick={() => (mode === "cancel" ? navigate("Rules") : props.onClose())}>
                {mode === "cancel" ? "Back" : "Cancel"}
              </button>
              <button
                className="btn primary"
                onClick={review}
                disabled={
                  step.busy || incomplete || rotationConflict || (mode === "change" && !changes && !props.checksOff)
                }
              >
                {step.busy ? "Checking…" : mode === "cancel" ? "Review cancellation" : "Review changes"}
              </button>
            </footer>
          )}
        </div>
      )}

      {(step.kind === "review" || step.kind === "signing") && (
        <ReviewStep
          review={step.review}
          account={props.me.label}
          labelOf={labelOf}
          signing={step.kind === "signing"}
          scheme={step.review.signingScheme}
          guardianLabel={props.me.guardian?.label}
          onBack={() => setStep({ kind: "form", error: undefined, busy: false })}
          onConfirm={() => confirm(step.review)}
        />
      )}

      {step.kind === "done" && (
        <>
          <h2 id="policy-title">{step.sent.answer.kind === "refused" ? "Not sent" : "Sent"}</h2>
          <div className="step">
            Signed in {(step.sent.signingMs / 1000).toFixed(2)} s with {step.signingScheme}
          </div>
          {step.sent.answer.kind === "accepted" && <p>{describeSent(step.sent)}. Activity shows it.</p>}
          {step.sent.answer.kind === "unconfirmed" && (
            <p className="note">
              Submission is unconfirmed ({step.sent.answer.reason}). The wallet asks for its status, and Activity shows
              whether it lands.
            </p>
          )}
          {step.sent.answer.kind === "refused" && (
            <p className="error">
              The node refused it: {step.sent.answer.reason}
              {step.newKey && ". The wallet will not sign with the new key."}
            </p>
          )}
          {step.expectation !== undefined && (
            <NodeAnswer expectation={step.expectation} answer={step.sent.answer} fault={step.sent.fault} />
          )}
          <p className="small mono">{step.sent.hash}</p>
          <div className="sheet-actions">
            <button className="btn primary big" onClick={props.onClose}>
              Done
            </button>
          </div>
        </>
      )}
    </Frame>
  );
}

function Frame(props: { editing: boolean; children: React.ReactNode }) {
  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-labelledby="policy-title">
      <div key={String(props.editing)} className={props.editing ? "sheet policy-editor" : "sheet"}>
        {props.children}
      </div>
    </div>
  );
}

/** The change the account requested last, as the node shows it. */
export function PendingNote(props: {
  pending: NonNullable<AccountState["policyState"]>["pendingChange"];
  labelOf: (address: string) => string;
}) {
  const pending = props.pending;
  if (pending === undefined) return null;
  const lines = describeChange(pending.proposedPolicy, props.labelOf).join(". ");
  return (
    <p className="note warn">
      Pending change · {lines}. Expected at {utcTime(pending.expectedActivationAt)}. Transfers are blocked until
      activation.
    </p>
  );
}

function ReviewStep(props: {
  account: string;
  labelOf: (address: string) => string;
  review: Review;
  signing: boolean;
  scheme: string;
  guardianLabel: string | undefined;
  onBack: () => void;
  onConfirm: () => void;
}) {
  const { review } = props;
  const preview = review.preview;
  const covered = preview.balanceAfter !== null;
  const unchecked = review.expectation !== undefined;
  const earliestDue = review.now + review.delaySeconds;
  const after = review.draft.proposedPolicy;
  const before = review.before;
  const authorizer = before.changePolicyTriplets[review.draft.tripletIndex];
  const addresses = [...new Set([...after.watchers, ...before.watchers])];
  return (
    <>
      <div className="title-line">
        <div className="policy-mark">
          <Icon name="shield" size={22} />
        </div>
        <div>
          <h2 id="policy-title">{review.cancelOnly ? "Review cancellation" : "Review changes"}</h2>
          <div className="byline">{props.account} · Step 2 of 2</div>
        </div>
      </div>
      <div className="policy-review">
        {review.cancelOnly && review.fault === "none" && <p>Your policy stays the same.</p>}
        <dl className="detail-list">
          {(["transferTriplets", "changePolicyTriplets"] as const).map((field) =>
            sameRules(before[field], after[field]) ? null : (
              <div key={field}>
                <dt>{field === "transferTriplets" ? "Transfers" : "Policy changes"}</dt>
                <dd>
                  {after[field].map((rule, i) => (
                    <div key={i}>{describeRule(rule)}</div>
                  ))}
                </dd>
              </div>
            ),
          )}
          {after.thresholdAsWatcher !== before.thresholdAsWatcher && (
            <div>
              <dt>Send alerts</dt>
              <dd>{after.thresholdAsWatcher === null ? "Off" : "On"}</dd>
            </div>
          )}
          {review.newKey && (
            <div>
              <dt>Signing key</dt>
              <dd>New {review.newKey.scheme} key</dd>
            </div>
          )}
          {after.guardian !== before.guardian && (
            <div>
              <dt>Guardian</dt>
              <dd>{after.guardian ? props.labelOf(after.guardian) : "None"}</dd>
            </div>
          )}
        </dl>
        {addresses.map((address) => {
          const added = !before.watchers.includes(address);
          const removed = !after.watchers.includes(address);
          return !added && !removed ? null : (
            <div className="review-watch" key={address}>
              <strong>
                {added ? "Follow" : "Remove"} · {props.labelOf(address)}
              </strong>
              <CopyFull value={address} what="watchtower address" />
            </div>
          );
        })}
        {review.newKey && (
          <p className="hint">The account keeps its address. The wallet switches keys once the change takes effect.</p>
        )}
        <details>
          <summary>Full proposed policy</summary>
          <ul className="review-transfers">
            {review.lines.map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
          {after.watchers.map((address) => (
            <div className="review-watch" key={address}>
              <CopyFull value={address} what="watchtower address" />
            </div>
          ))}
        </details>
      </div>
      <div className="note warn">
        <strong>This cancels all waiting transfers.</strong>
        {authorizer && <div>Current rule · {describeRule(authorizer)}</div>}
        {review.delaySeconds === 0
          ? "It can take effect in the inclusion block. A watcher alert can delay activation."
          : `It waits ${formatDuration(review.delaySeconds)} from the block that includes it: due at ${utcTime(earliestDue)} at the earliest. Until then the node refuses this account's transfers.`}{" "}
        {review.replaces && " It replaces the change that waits."}
      </div>
      {review.draft.signingMode === "both" && (
        <p className="note">
          Signed by this account&apos;s key and co-signed by its guardian, {props.guardianLabel}, whose key this wallet
          derives: anyone can, on a devnet.
        </p>
      )}
      <dl className="facts">
        <dt>Fee, at most</dt>
        <dd>{formatAmount(preview.maxFee)}</dd>
        <dt className="small">Gas</dt>
        <dd className="small">{formatAmount(String(preview.gas))}</dd>
        <dt>Balance after</dt>
        <dd>{covered ? formatAmount(preview.balanceAfter ?? "0") : "Not enough"}</dd>
      </dl>
      {!covered && (
        <p className={unchecked ? "note warn" : "error"}>
          The balance does not cover a fee of up to {formatAmount(preview.maxFee)}.
        </p>
      )}
      {review.warnings.map((warning) => (
        <p key={warning} className="note warn">
          {warning}
        </p>
      ))}
      {review.expectation !== undefined && (
        <dl className="facts unchecked">
          <dt>Fault</dt>
          <dd>{CHANGE_FAULTS.find((fault) => fault.id === review.fault)?.label}</dd>
          <dt>Nonce, priority, signers</dt>
          <dd className="num">
            {review.draft.nonce} · {review.draft.priority} · {review.draft.signingMode}
          </dd>
          <dt>Expected</dt>
          <dd>{review.expectation.text}</dd>
        </dl>
      )}
      <div className="sheet-actions">
        <button className="btn" onClick={props.onBack} disabled={props.signing}>
          Back
        </button>
        <button
          className={unchecked ? "btn warn big" : "btn primary big"}
          onClick={props.onConfirm}
          disabled={props.signing || (!covered && !unchecked)}
        >
          {props.signing
            ? `Signing with ${props.scheme}…`
            : unchecked
              ? "Send unchecked"
              : review.draft.signingMode === "both"
                ? "Sign with both keys"
                : "Confirm"}
        </button>
      </div>
    </>
  );
}

/**
 * The action of `draft` on network `networkId`, at twice the next base price (or 1), as Send prices a
 * payment, and at least at its priority, which the node refuses above the price.
 */
function actionOf(draft: ChangeDraft, networkId: number, nextBasePrice: string): ActionRequest {
  return {
    network: networkId,
    nonce: draft.nonce,
    price: offeredPriceAtLeast(nextBasePrice, draft.priority),
    priority: draft.priority,
    signingMode: draft.signingMode,
    action: { kind: "changePolicy", proposedPolicy: draft.proposedPolicy, tripletIndex: draft.tripletIndex },
  };
}
