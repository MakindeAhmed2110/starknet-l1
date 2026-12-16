"use client";

import { errorText } from "@/lib/errorText";
import { useState } from "react";

import type { ActiveAccount } from "@/lib/accounts";
import { formatAmount, offeredPrice } from "@/lib/amounts";
import {
  ALERT_FAULTS,
  type AlertContext,
  type AlertDraft,
  type AlertFaultId,
  activeAlert,
  alertFaultUnavailable,
  applyAlertFault,
  brokenAlertRule,
  expectAlertAnswer,
  expiryOf,
  levelText,
} from "@/lib/alerts";
import { type Expectation, pendingStop, tamperRaw } from "@/lib/faults";
import type { AccountState, DelayParams, NodeApi } from "@/lib/nodeApi";
import { type SentTransaction, describeSent, utcTime } from "@/lib/sentLog";
import type { ActionPreview, ActionRequest } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

import { FaultPicker } from "./FaultPicker";
import { NodeAnswer } from "./NodeAnswer";

interface AlertSheetProps {
  api: NodeApi;
  signer: SignerClient;
  networkId: number;
  scheme: string;
  delayParams: DelayParams;
  /** The watchtower that raises the alert. */
  me: ActiveAccount;
  /** The account as last read. */
  myAccount: AccountState;
  /** A submission from this wallet still awaiting inclusion for this account. */
  submission?: Pick<SentTransaction, "nonce" | "status"> | undefined;
  nextBasePrice: string;
  /** Whether the wallet's checks are off: it then sends what it would stop, with a fault if one is picked. */
  checksOff: boolean;
  onClose: () => void;
  onSent: (sent: SentTransaction) => void;
}

interface Review {
  draft: AlertDraft;
  /** The request the review previewed, at the price it showed: Confirm signs this one. */
  request: ActionRequest;
  /** When the alert would expire if a block stamped at `now` takes it. */
  expiresAt: number | undefined;
  preview: ActionPreview;
  fault: AlertFaultId;
  expectation: Expectation | undefined;
  warnings: string[];
}

type Step =
  | { kind: "form"; error: string | undefined; busy: boolean }
  | { kind: "review"; review: Review }
  | { kind: "signing"; review: Review }
  | { kind: "done"; sent: SentTransaction; expectation: Expectation | undefined };

/** Raises a watchtower's alert to a level of the network's table; then a review, then sign. */
export function AlertSheet(props: AlertSheetProps) {
  const params = props.delayParams;
  const timestamp = props.myAccount.config?.timestamp ?? 0;
  const active = activeAlert(props.myAccount.alert, timestamp);
  const lowestAbove = params.alertDelaysSecs.findIndex((_, index) => active === undefined || index + 1 > active.level);
  // None picked when no level is above the active one: each is refused with the checks on.
  const [level, setLevel] = useState<number | undefined>(lowestAbove === -1 ? undefined : lowestAbove + 1);
  const [step, setStep] = useState<Step>({ kind: "form", error: undefined, busy: false });
  const [pickedFault, setFault] = useState<AlertFaultId>("none");
  const fault = props.checksOff ? pickedFault : "none";

  async function review() {
    if (level === undefined) return;
    const fail = (error: string) => setStep({ kind: "form", error, busy: false });
    setStep({ kind: "form", error: undefined, busy: true });
    const warnings: string[] = [];
    try {
      // Read now, not at the last poll: the nonce and the alert may have moved.
      const read = await props.api.account(props.me.address);
      // A node that reports no config carries no time in the account read: the tip's is the time.
      const current = read.config;
      const now = current?.timestamp ?? (await props.api.tip()).timestamp;
      const hasPending = props.submission?.nonce === read.nonce;
      const pendingError = pendingStop(hasPending, props.checksOff || props.submission?.status !== undefined, warnings);
      if (pendingError !== undefined) return fail(pendingError);
      const context: AlertContext = { address: props.me.address, alert: read.alert, now, params };
      const built: AlertDraft = { nonce: read.nonce, priority: "1", level };
      const broken = brokenAlertRule(built.level, built.priority, context);
      if (broken !== undefined) {
        if (!props.checksOff) return fail(broken.text);
        warnings.push(broken.text);
      }
      const nowActive = activeAlert(read.alert, now);
      const unavailable = alertFaultUnavailable(fault, read.nonce, nowActive);
      if (unavailable !== undefined) return fail(unavailable);
      const draft = applyAlertFault(fault, built, read.nonce, nowActive, params);
      const request = actionOf(draft, props.networkId, props.nextBasePrice);
      const preview = await props.signer.previewAction(props.me.key, request, {
        definition: current?.inForce,
        basePrice: props.nextBasePrice,
        balance: read.balance,
      });
      setStep({
        kind: "review",
        review: {
          draft,
          request,
          expiresAt: expiryOf(draft.level, now, nowActive, params),
          preview,
          fault,
          expectation: props.checksOff
            ? expectAlertAnswer(fault, draft, read.nonce, context, preview.balanceAfter !== null, hasPending)
            : undefined,
          warnings,
        },
      });
    } catch (error) {
      fail(errorText(error));
    }
  }

  async function confirm(review: Review) {
    setStep({ kind: "signing", review });
    try {
      const signed = await props.signer.signAction(props.me.key, review.request);
      const sentAt = Date.now();
      const answer = await props.api.submitSigned(tamperRaw(review.fault, signed.raw), signed.hash);
      const sent: SentTransaction = {
        kind: "alert",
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
        alertLevel: review.draft.level,
        fault: review.fault === "none" ? undefined : ALERT_FAULTS.find((each) => each.id === review.fault)?.label,
      };
      props.onSent(sent);
      setStep({ kind: "done", sent, expectation: review.expectation });
    } catch (error) {
      setStep({ kind: "form", error: errorText(error), busy: false });
    }
  }

  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-labelledby="alert-title">
      <div className="sheet">
        {step.kind === "form" && (
          <>
            <h2 id="alert-title">Alert</h2>
            <div className="step">Step 1 of 2</div>
            <p>
              This account is one of the network&apos;s watchtowers. An alert makes every account that follows it wait:
              while it is active, their transfers wait at least its level&apos;s step from their request, and a config
              change of theirs not yet due when the alert is raised, and due before it expires, waits until it does.
            </p>
            <AlertNote alert={props.myAccount.alert} now={timestamp} params={params} />
            <fieldset className="choice">
              <legend>Level</legend>
              {params.alertDelaysSecs.map((_, index) => {
                const each = index + 1;
                const notAbove = active !== undefined && each <= active.level;
                return (
                  <label key={each}>
                    <input
                      type="radio"
                      name="alert-level"
                      checked={level === each}
                      disabled={notAbove && !props.checksOff}
                      onChange={() => setLevel(each)}
                    />
                    {levelText(each, params)}
                    {notAbove ? " (not above the active alert)" : ""}
                  </label>
                );
              })}
              <span className="hint small">An alert only rises: one at or below the active level is refused, and it ends when it expires.</span>
            </fieldset>
            {props.checksOff && (
              <FaultPicker
                faults={ALERT_FAULTS}
                fault={pickedFault}
                unavailable={(id) => alertFaultUnavailable(id, props.myAccount.nonce, active)}
                onChange={setFault}
              />
            )}
            {step.error !== undefined && <p className="error">{step.error}</p>}
            <div className="sheet-actions">
              <button className="btn" onClick={props.onClose}>
                Cancel
              </button>
              <button className="btn primary big" onClick={review} disabled={step.busy || level === undefined}>
                {step.busy ? "Checking…" : "Review"}
              </button>
            </div>
          </>
        )}

        {(step.kind === "review" || step.kind === "signing") && (
          <ReviewStep
            review={step.review}
            signing={step.kind === "signing"}
            scheme={props.scheme}
            params={params}
            onBack={() => setStep({ kind: "form", error: undefined, busy: false })}
            onConfirm={() => confirm(step.review)}
          />
        )}

        {step.kind === "done" && (
          <>
            <h2 id="alert-title">{step.sent.answer.kind === "refused" ? "Not sent" : "Sent"}</h2>
            <div className="step">
              Signed in {(step.sent.signingMs / 1000).toFixed(2)} s with {props.scheme}
            </div>
            {step.sent.answer.kind === "accepted" && <p>{describeSent(step.sent)}. Activity shows it.</p>}
            {step.sent.answer.kind === "unconfirmed" && (
              <p className="note">
                Submission is unconfirmed ({step.sent.answer.reason}). The wallet asks for its status, and Activity
                shows whether it lands.
              </p>
            )}
            {step.sent.answer.kind === "refused" && <p className="error">The node refused it: {step.sent.answer.reason}</p>}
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
      </div>
    </div>
  );
}

/** A watchtower's own alert, as its record holds it at `now`. */
export function AlertNote(props: { alert: AccountState["alert"]; now: number; params: DelayParams }) {
  const alert = props.alert;
  if (alert === undefined) return <p className="note">This watchtower has raised no alert.</p>;
  if (activeAlert(alert, props.now) === undefined) {
    return (
      <p className="note">
        Its last alert, {levelText(alert.level, props.params)}, expired at {utcTime(alert.expiresAt)}.
      </p>
    );
  }
  return (
    <p className="note warn">
      An alert is active: {levelText(alert.level, props.params)}, raised at {utcTime(alert.raisedAt)}, until{" "}
      {utcTime(alert.expiresAt)}.
    </p>
  );
}

function ReviewStep(props: {
  review: Review;
  signing: boolean;
  scheme: string;
  params: DelayParams;
  onBack: () => void;
  onConfirm: () => void;
}) {
  const { review } = props;
  const preview = review.preview;
  const covered = preview.balanceAfter !== null;
  const unchecked = review.expectation !== undefined;
  return (
    <>
      <h2 id="alert-title">Review</h2>
      <div className="step">Step 2 of 2</div>
      <ul className="review-transfers">
        <li>Raise the alert to {levelText(review.draft.level, props.params)}</li>
      </ul>
      {review.expiresAt !== undefined && (
        <p className="note">
          Active from the block that includes it until {utcTime(review.expiresAt)} at the earliest. Every account that
          follows this watchtower waits for it.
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
          <dd>{ALERT_FAULTS.find((fault) => fault.id === review.fault)?.label}</dd>
          <dt>Nonce, priority, level</dt>
          <dd className="num">
            {review.draft.nonce} · {review.draft.priority} · {review.draft.level}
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
          {props.signing ? `Signing with ${props.scheme}…` : unchecked ? "Send unchecked" : "Confirm"}
        </button>
      </div>
    </>
  );
}

/** The action of `draft` on network `networkId`, at twice the next base price (or 1), as Send prices a payment. */
function actionOf(draft: AlertDraft, networkId: number, nextBasePrice: string): ActionRequest {
  return {
    network: networkId,
    nonce: draft.nonce,
    price: offeredPrice(nextBasePrice),
    priority: draft.priority,
    signerSet: "owner",
    action: { kind: "alert", level: draft.level },
  };
}

