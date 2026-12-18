"use client";

import { errorText } from "@/lib/errorText";
import { useEffect, useRef, useState } from "react";

import { type ActiveAccount, type KeyRef, type ReplacementKey, randomSeedHex, submitKeepingKey, withSender } from "@/lib/accounts";
import { isRecoveryRow, newKeyLine, withOneKey } from "@/lib/recovery";
import { SchemeSelect } from "./SchemeSelect";
import { formatAmount, offeredPriceAtLeast } from "@/lib/amounts";
import {
  CHANGE_FAULTS, type ChangeContext, type ChangeDraft, type ChangeFaultId, applyChangeFault,
  brokenChangeRule, changeFaultUnavailable, changeFrom, delayText, describeChange, describeRule, expectChangeAnswer, formOf,
} from "@/lib/policyChange";
import { DELAY_SECONDS, formatDuration } from "@/lib/duration";
import { type Expectation, pendingStop, tamperRaw } from "@/lib/faults";
import { type AccountState, type DelayParams, MAX_WATCHERS, type NodeApi, withOwnerKey } from "@/lib/nodeApi";
import { type SentTransaction, describeSent, utcTime } from "@/lib/sentLog";
import type { ActionPreview, ActionRequest } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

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

type Mode = "change" | "cancel";

interface Review {
  draft: ChangeDraft;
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
  | { kind: "done"; sent: SentTransaction; expectation: Expectation | undefined; newKey: boolean; signingScheme: string };

/** Re-submit the active policy to cancel transfers without editing any rule. */
export function PolicySheet(props: PolicySheetProps) {
  const policyState = props.myAccount.policyState;
  const inForce = withOwnerKey(policyState.inForce, props.me.keySlot);
  const [mode, setMode] = useState<Mode>("change");
  const [form, setForm] = useState(() => formOf(inForce));
  const [rotate, setRotate] = useState(false);
  const [newScheme, setNewScheme] = useState(props.scheme);
  const [index, setIndex] = useState(0);
  const [step, setStep] = useState<Step>({ kind: "form", error: undefined, busy: false });
  const [pickedFault, setFault] = useState<ChangeFaultId>("none");
  const fault = props.checksOff ? pickedFault : "none";
  const seededFrom = useRef(JSON.stringify(inForce));
  useEffect(() => {
    const seed = JSON.stringify(inForce);
    if (seed === seededFrom.current) return;
    seededFrom.current = seed;
    setForm(formOf(inForce));
    setIndex(0);
  }, [inForce]);
  const policy = inForce;
  const fields = form;
  const faultContext: ChangeContext = {
    address: props.me.address, nonce: props.myAccount.nonce, policy,
    pending: policyState.pendingChange, now: props.timestamp, params: props.delayParams,
  };
  const watchers = [...new Set([...props.watcherChoices, ...policy.watchers])];
  // The first change rule takes the change delay the form sets: a recovery rule there takes it too.
  const recoveryRow = policy.changePolicyTriplets.slice(1).find(isRecoveryRow);
  const recoveryFirst = policy.changePolicyTriplets[0] !== undefined && isRecoveryRow(policy.changePolicyTriplets[0]);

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
      const edited = mode === "cancel" ? policy : changeFrom(policy, fields);
      // A rotation's key is made at Review, so the preview signs over the policy that names it.
      const newKey = mode === "change" && rotate
        ? { scheme: newScheme, seed: randomSeedHex(await props.signer.seedLength(newScheme)) }
        : undefined;
      const proposedPolicy = newKey === undefined
        ? edited
        : withOneKey(edited, (await props.signer.loadKey({ kind: "seed", ...newKey })).keySlot);
      if (mode === "change" && JSON.stringify(proposedPolicy) === JSON.stringify(policy)) {
        const text = "Nothing differs from the policy in force. To cancel the waiting transfers, pick that instead.";
        if (!props.checksOff) return fail(text);
        warnings.push(text);
      }
      const pending = current.pendingChange;
      const context: ChangeContext = { ...faultContext, now, pending, nonce: mine.nonce };
      const unavailable = changeFaultUnavailable(fault, context);
      if (unavailable) return fail(unavailable);
      const row = policy.changePolicyTriplets[index]!;
      const draft = applyChangeFault(fault, {
        nonce: mine.nonce, priority: "1", signingMode: row.guardianRequired ? "both" : "owner",
        tripletIndex: index, proposedPolicy,
      }, context);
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
          lines: [...describeChange(draft.proposedPolicy, props.labelOf), ...(newKey === undefined ? [] : [newKeyLine(newKey.scheme)])],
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
      const answer = review.newKey === undefined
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
        kind: "done", sent, expectation: review.expectation, newKey: review.newKey !== undefined,
        signingScheme: review.signingScheme,
      });
    } catch (error) {
      setStep({ kind: "form", error: errorText(error), busy: false });
    }
  }

  return (
    <Frame>
      {step.kind === "form" && (
        <>
          <h2 id="policy-title">Policy</h2>
          <div className="step">Step 1 of 2</div>
          <dl className="facts">
            <dt>Transfers</dt>
            <dd>{policy.transferTriplets.map(describeRule).join(", ")}</dd>
            <dt>Policy changes</dt>
            <dd>{policy.changePolicyTriplets.map(describeRule).join(", ")}</dd>
            <dt>Guardian</dt>
            <dd>{policy.guardian === null ? "none" : props.labelOf(policy.guardian)}</dd>
            <dt>Watchtowers</dt>
            <dd>{policy.watchers.length === 0 ? "none" : policy.watchers.map(props.labelOf).join(", ")}</dd>
          </dl>
          {policyState.pendingChange !== undefined && (
            <PendingNote pending={policyState.pendingChange} labelOf={props.labelOf} />
          )}
          <fieldset className="choice">
            <legend>What to send</legend>
            <label>
              <input type="radio" name="policy-mode" checked={mode === "change"} onChange={() => setMode("change")} />
              Change the policy
            </label>
            <label>
              <input type="radio" name="policy-mode" checked={mode === "cancel"} onChange={() => setMode("cancel")} />
              Cancel waiting transfers and keep the current policy
            </label>
          </fieldset>
          {mode === "change" && (
            <>
              <div className="field">
                <label htmlFor="policy-transfer-delay">Transfer delay (first rule)</label>
                <select id="policy-transfer-delay" value={form.transferDelay}
                  onChange={(e) => setForm({ ...form, transferDelay: Number(e.target.value) })}>
                  {DELAY_SECONDS.slice(0, 9).map((_, tag) => <option key={tag} value={tag}>{delayText(tag)}</option>)}
                </select>
              </div>
              <div className="field">
                <label htmlFor="policy-change-delay">Policy delay (first rule)</label>
                <select id="policy-change-delay" value={form.changeDelay}
                  onChange={(e) => setForm({ ...form, changeDelay: Number(e.target.value) })}>
                  {DELAY_SECONDS.map((_, tag) => <option key={tag} value={tag}>{delayText(tag)}</option>)}
                </select>
              </div>
              <fieldset className="choice">
                <legend>Alerts</legend>
                <label>
                  <input type="checkbox" checked={form.alerts} onChange={(e) => setForm({ ...form, alerts: e.target.checked })} />
                  Allow this account to send alerts
                </label>
              </fieldset>
              <fieldset className="choice">
                <legend>Key</legend>
                <label>
                  <input type="checkbox" checked={rotate} onChange={(e) => setRotate(e.target.checked)} />
                  Replace this account&apos;s key with a new one made in this browser
                </label>
                {rotate && props.schemes.length > 1 && (
                  <SchemeSelect id="policy-new-scheme" label="Scheme of the new key" schemes={props.schemes}
                    value={newScheme} onChange={setNewScheme} />
                )}
                <span className="hint small">
                  The account keeps its address. Once the change is in force, the wallet signs with the new key.
                </span>
              </fieldset>
              <fieldset className="choice">
                <legend>Recovery</legend>
                <label>
                  <input type="checkbox" checked={form.recovery} disabled={policy.guardian === null && !form.recovery}
                    onChange={(e) => setForm({ ...form, recovery: e.target.checked })} />
                  Let the guardian alone replace this account&apos;s keys
                </label>
                <span className="hint small">
                  {policy.guardian === null
                    ? "Needs a guardian, which this account does not have."
                    : !form.recovery && (recoveryFirst || recoveryRow !== undefined)
                      ? "This change removes the recovery rule."
                      : recoveryFirst
                      ? "The recovery rule is the first policy rule: it waits the change delay set above."
                      : recoveryRow === undefined
                      ? "A recovery rule added now waits as long as the first policy rule."
                      : `The recovery rule keeps its delay, ${delayText(recoveryRow.delay)}, whatever the first policy rule's.`}
                </span>
              </fieldset>
              <fieldset className="choice">
                <legend>Watchtowers</legend>
                {watchers.map((address) => (
                  <label key={address}>
                    <input type="checkbox" checked={form.watchers.includes(address)}
                      disabled={!form.watchers.includes(address) && form.watchers.length >= MAX_WATCHERS}
                      onChange={(e) => setForm({ ...form, watchers: e.target.checked
                        ? [...form.watchers, address] : form.watchers.filter((id) => id !== address) })}
                    />
                    {props.labelOf(address)}
                  </label>
                ))}
                <span className="hint small">Follow up to {MAX_WATCHERS} accounts. Their alerts can delay transfers and changes.</span>
              </fieldset>
            </>
          )}
          {policy.changePolicyTriplets.length > 1 && (
            <fieldset className="choice">
              <legend>Authorize this change</legend>
              {policy.changePolicyTriplets.map((row, i) => (
                <label key={i}>
                  <input type="radio" name="policy-rule" checked={index === i}
                    disabled={row.ownerThreshold !== 1} onChange={() => setIndex(i)} />
                  {describeRule(row)}
                </label>
              ))}
            </fieldset>
          )}
          {props.checksOff && (
            <FaultPicker
              faults={CHANGE_FAULTS}
              fault={pickedFault}
              unavailable={(id) => changeFaultUnavailable(id, faultContext)}
              onChange={setFault}
            />
          )}
          {step.error !== undefined && <p className="error">{step.error}</p>}
          <div className="sheet-actions">
            <button className="btn" onClick={props.onClose}>
              Cancel
            </button>
            <button className="btn primary big" onClick={review} disabled={step.busy}>
              {step.busy ? "Checking…" : "Review"}
            </button>
          </div>
        </>
      )}

      {(step.kind === "review" || step.kind === "signing") && (
        <ReviewStep
          review={step.review}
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
              Submission is unconfirmed ({step.sent.answer.reason}). The wallet asks for its status, and Activity
              shows whether it lands.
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

function Frame(props: { children: React.ReactNode }) {
  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-labelledby="policy-title">
      <div className="sheet">{props.children}</div>
    </div>
  );
}

/** The change the account requested last, as the node shows it. */
export function PendingNote(props: { pending: NonNullable<AccountState["policyState"]>["pendingChange"]; labelOf: (address: string) => string }) {
  const pending = props.pending;
  if (pending === undefined) return null;
  const lines = describeChange(pending.proposedPolicy, props.labelOf).join(". ");
  return (
    <p className="note warn">
      Pending change · {lines}. Expected at {utcTime(pending.expectedActivationAt)}.
      Transfers are blocked until activation.
    </p>
  );
}

function ReviewStep(props: {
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
  return (
    <>
      <h2 id="policy-title">Review</h2>
      <div className="step">Step 2 of 2</div>
      <ul className="review-transfers">
        {review.lines.map((line) => (
          <li key={line}>{line}</li>
        ))}
      </ul>
      <p className="note">
        {review.delaySeconds === 0
          ? "It can take effect in the inclusion block. A watcher alert can delay activation."
          : `It waits ${formatDuration(review.delaySeconds)} from the block that includes it: due at ${utcTime(earliestDue)} at the earliest. Until then the node refuses this account's transfers.`}{" "}
        It cancels the transfers of this account that wait for their release.
        {review.replaces && " It replaces the change that waits."}
      </p>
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
        <p className={unchecked ? "note warn" : "error"}>The balance does not cover a fee of up to {formatAmount(preview.maxFee)}.</p>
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

/** A whole number of seconds typed in a field, or `undefined` for anything else. */
