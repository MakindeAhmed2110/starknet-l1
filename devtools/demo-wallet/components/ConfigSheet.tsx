"use client";

import { useEffect, useRef, useState } from "react";

import type { ActiveAccount } from "@/lib/accounts";
import { formatAmount } from "@/lib/amounts";
import {
  CHANGE_FAULTS,
  type ChangeContext,
  type ChangeDraft,
  type ChangeFaultContext,
  type ChangeFaultId,
  NO_CHANGE,
  applyChangeFault,
  brokenChangeRule,
  changeDelaySeconds,
  changeFaultUnavailable,
  changeFrom,
  delayText,
  describeChange,
  dueTime,
  expectChangeAnswer,
  formOf,
  isTrivial,
  signerSetText,
  spacingEnd,
} from "@/lib/configChange";
import { type Expectation, answerMatches, tamperRaw } from "@/lib/faults";
import {
  type AccountState,
  type DelayParams,
  MAX_WATCHTOWERS,
  type NodeApi,
  NodeApiError,
  type PendingChange,
  type TransferDelays,
} from "@/lib/nodeApi";
import { type SentTransaction, describeSent, utcTime } from "@/lib/sentLog";
import type { ActionPreview, ActionRequest, DefinitionView, SignerSetName } from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";

import { FaultPicker } from "./FaultPicker";

interface ConfigSheetProps {
  api: NodeApi;
  signer: SignerClient;
  networkId: number;
  scheme: string;
  transferDelays: TransferDelays;
  delayParams: DelayParams;
  /** The account whose config changes. */
  me: ActiveAccount;
  /** The account as last read. */
  myAccount: AccountState;
  nextBasePrice: string;
  /** Whether the wallet's checks are off: it then sends what it would stop, with a fault if one is picked. */
  checksOff: boolean;
  /** How the wallet names an address: "Account 504", or its short form. */
  labelOf: (address: string) => string;
  onClose: () => void;
  onSent: (sent: SentTransaction) => void;
}

type Mode = "change" | "cancel";

interface Review {
  draft: ChangeDraft;
  lines: string[];
  /** How long it waits, in seconds, under the config in force. */
  delaySeconds: number;
  /** The tip's timestamp when it was reviewed: the earliest its block can be stamped. */
  now: number;
  /** Whether it replaces a change that waits. */
  replaces: boolean;
  preview: ActionPreview;
  fault: ChangeFaultId;
  expectation: Expectation | undefined;
  warnings: string[];
  /** The request reviewed, which Confirm signs: its price is the one the preview shows. */
  request: ActionRequest;
}

type Step =
  | { kind: "form"; error: string | undefined; busy: boolean }
  | { kind: "review"; review: Review }
  | { kind: "signing"; review: Review }
  | { kind: "done"; sent: SentTransaction; expectation: Expectation | undefined };

/** The form's fields as the config in force sets them, as text inputs hold them; zero and none without one. */
function fieldsOf(inForce: DefinitionView | undefined): { transferDelay: string; ownerDelay: string; watchtowers: string[] } {
  const form = inForce === undefined ? undefined : formOf(inForce);
  return {
    transferDelay: String(form?.transferDelaySeconds ?? 0),
    ownerDelay: String(form?.ownerDelaySeconds ?? 0),
    watchtowers: form?.watchtowers ?? [],
  };
}

/**
 * Changes the account's config, or cancels its delayed transfers with the change that sets
 * nothing; then a review, then sign.
 */
export function ConfigSheet(props: ConfigSheetProps) {
  const config = props.myAccount.config;
  const inForce = config?.inForce;
  const [mode, setMode] = useState<Mode>("change");
  const [transferDelay, setTransferDelay] = useState(() => fieldsOf(inForce).transferDelay);
  const [ownerDelay, setOwnerDelay] = useState(() => fieldsOf(inForce).ownerDelay);
  const [watchtowers, setWatchtowers] = useState<string[]>(() => fieldsOf(inForce).watchtowers);
  const hasGuardian = inForce?.guardian !== null && inForce?.guardian !== undefined;
  const [signerSet, setSignerSet] = useState<SignerSetName>(hasGuardian ? "both" : "owner");
  const [step, setStep] = useState<Step>({ kind: "form", error: undefined, busy: false });
  // A config that comes into force while the sheet is open, as a change that falls due, seeds
  // the form again: Review builds its change from the fields, against the config in force.
  const seededFrom = useRef(JSON.stringify(inForce ?? null));
  useEffect(() => {
    const seed = JSON.stringify(inForce ?? null);
    if (seed === seededFrom.current) return;
    seededFrom.current = seed;
    const fields = fieldsOf(inForce);
    setTransferDelay(fields.transferDelay);
    setOwnerDelay(fields.ownerDelay);
    setWatchtowers(fields.watchtowers);
    setSignerSet(inForce?.guardian !== null && inForce?.guardian !== undefined ? "both" : "owner");
  }, [inForce]);
  const [pickedFault, setFault] = useState<ChangeFaultId>("none");
  const fault = props.checksOff ? pickedFault : "none";
  const pendingNotDue = config?.pendingChange?.due === false ? config.pendingChange : undefined;
  const insideSpacingAt = (pending: PendingChange | undefined, now: number) =>
    pending !== undefined && now < spacingEnd(pending, props.transferDelays, props.delayParams);
  const faultContext: ChangeFaultContext = {
    nonce: props.myAccount.nonce,
    pendingNotDue,
    insideSpacing: insideSpacingAt(pendingNotDue, config?.timestamp ?? 0),
  };

  if (config === undefined || inForce === undefined) {
    return (
      <Frame>
        <h2 id="config-title">Config</h2>
        <p>
          The node reported no config for this account, as a node older than this wallet does. Config needs
          a node that reports the account&apos;s config.
        </p>
        <div className="sheet-actions">
          <button className="btn primary big" onClick={props.onClose}>
            Close
          </button>
        </div>
      </Frame>
    );
  }
  const definition: DefinitionView = inForce;

  async function review() {
    const fail = (error: string) => setStep({ kind: "form", error, busy: false });
    const parsedTransfer = parseSeconds(transferDelay);
    const parsedOwner = parseSeconds(ownerDelay);
    if (mode === "change") {
      if (parsedTransfer === undefined) return fail("The transfer delay is a whole number of seconds.");
      if (parsedOwner === undefined) return fail("The owner delay is a whole number of seconds.");
    }
    const guardian = props.me.guardian;
    const noGuardianKey = "This account's guardian is one whose key this wallet cannot derive, so it cannot co-sign.";
    if (signerSet === "both" && guardian?.key === undefined) return fail(noGuardianKey);
    setStep({ kind: "form", error: undefined, busy: true });
    const warnings: string[] = [];
    try {
      // Read now, not at the last poll: the nonce and the change that waits may have moved. The
      // guardian too, whose definition a draft that a fault signs with both keys needs.
      const accounts = await props.api.accounts([props.me.address, ...(guardian !== undefined ? [guardian.address] : [])]);
      const read = (address: string): AccountState => {
        const state = accounts.get(address);
        if (state === undefined) throw new NodeApiError(-32603, "the node answered no result", undefined);
        if (state instanceof NodeApiError) throw state;
        return state;
      };
      const mine = read(props.me.address);
      const current = mine.config;
      if (current === undefined) return fail("The node shows no config for this account.");
      if (mine.poolTx !== undefined) {
        const text =
          "This account has a transaction in the pool. The pool holds one per account: send once it is in a block.";
        if (!props.checksOff) return fail(text);
        warnings.push(text);
      }
      const change =
        mode === "cancel"
          ? NO_CHANGE
          : changeFrom(current.inForce, {
              transferDelaySeconds: parsedTransfer ?? 0,
              ownerDelaySeconds: parsedOwner ?? 0,
              watchtowers,
            });
      if (mode === "change" && isTrivial(change)) {
        const text = "Nothing differs from the config in force. To cancel the waiting transfers, pick that instead.";
        if (!props.checksOff) return fail(text);
        warnings.push(text);
      }
      const pending = current.pendingChange?.due === false ? current.pendingChange : undefined;
      const context: ChangeContext & { nonce: number; hasGuardian: boolean } = {
        address: props.me.address,
        definition: current.inForce,
        pendingNotDue: pending,
        now: current.timestamp,
        transferDelays: props.transferDelays,
        params: props.delayParams,
        nonce: mine.nonce,
        hasGuardian: current.inForce.guardian !== null,
      };
      const built: ChangeDraft = { nonce: mine.nonce, priority: "1", signerSet, change };
      const broken = brokenChangeRule(built.change, built.signerSet, built.priority, context);
      if (broken !== undefined) {
        if (!props.checksOff) return fail(broken.text);
        warnings.push(broken.text);
      }
      const unavailable = changeFaultUnavailable(fault, {
        ...faultContext,
        nonce: mine.nonce,
        pendingNotDue: pending,
        insideSpacing: insideSpacingAt(pending, current.timestamp),
      });
      if (unavailable !== undefined) return fail(unavailable);
      const draft = applyChangeFault(
        fault,
        built,
        { ...context, pendingNotDue: pending },
        props.transferDelays,
        props.delayParams,
      );
      // The guardian's key and definition for the signer set the draft has, which a fault may
      // have changed to the guardian's and the owner's.
      if (draft.signerSet === "both" && guardian?.key === undefined) return fail(noGuardianKey);
      let guardianDefinition: DefinitionView | undefined;
      if (draft.signerSet === "both" && guardian !== undefined) {
        guardianDefinition = read(guardian.address).config?.inForce;
        if (guardianDefinition === undefined) {
          return fail(
            `The node reported no config for ${guardian.label}, this account's guardian, so the wallet cannot check its key co-signs.`,
          );
        }
      }
      const request = actionOf(draft, props.networkId, props.nextBasePrice);
      const preview = await props.signer.previewAction(props.me.key, request, {
        definition: current.inForce,
        guardianDefinition,
        basePrice: props.nextBasePrice,
        balance: mine.balance,
      });
      setStep({
        kind: "review",
        review: {
          draft,
          lines: describeChange(draft.change, props.labelOf),
          delaySeconds: changeDelaySeconds(current.inForce, draft.signerSet) ?? 0,
          now: current.timestamp,
          replaces: pending !== undefined,
          preview,
          fault,
          expectation: props.checksOff
            ? expectChangeAnswer(fault, draft, context, preview.balanceAfter !== null, mine.poolTx !== undefined)
            : undefined,
          warnings,
          request,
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
        props.me.key,
        review.request,
        review.draft.signerSet === "both" ? props.me.guardian?.key : undefined,
      );
      const sentAt = Date.now();
      const answer = await props.api.submitSigned(tamperRaw(review.fault, signed.raw), signed.hash);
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
        ...(review.draft.signerSet === "both" ? { coSignedBy: props.me.guardian?.label } : {}),
      };
      props.onSent(sent);
      setStep({ kind: "done", sent, expectation: review.expectation });
    } catch (error) {
      setStep({ kind: "form", error: errorText(error), busy: false });
    }
  }

  return (
    <Frame>
      {step.kind === "form" && (
        <>
          <h2 id="config-title">Config</h2>
          <div className="step">Step 1 of 2</div>
          <dl className="facts">
            <dt>Transfer delay</dt>
            <dd>{delayText(definition.transferDelaySeconds)}</dd>
            <dt>Owner delay</dt>
            <dd>{delayText(definition.ownerDelaySeconds)}</dd>
            <dt>Recovery</dt>
            <dd>
              {definition.recoveryDelaySeconds === null
                ? "off"
                : `after ${delayText(definition.recoveryDelaySeconds)}`}
            </dd>
            <dt>Guardian</dt>
            <dd>{definition.guardian === null ? "none" : props.labelOf(definition.guardian)}</dd>
            <dt>Watchtowers</dt>
            <dd>{definition.watchtowers.length === 0 ? "none" : definition.watchtowers.map(props.labelOf).join(", ")}</dd>
            <dt>Canceled</dt>
            <dd>
              {config.cancelCount === 1 ? "once" : `${config.cancelCount} times`}
            </dd>
          </dl>
          {config.pendingChange !== undefined && (
            <PendingNote pending={config.pendingChange} labelOf={props.labelOf} />
          )}
          <fieldset className="choice">
            <legend>What to send</legend>
            <label>
              <input type="radio" name="config-mode" checked={mode === "change"} onChange={() => setMode("change")} />
              Change the config
            </label>
            <label>
              <input type="radio" name="config-mode" checked={mode === "cancel"} onChange={() => setMode("cancel")} />
              Cancel the waiting transfers: a change that sets nothing
            </label>
          </fieldset>
          {mode === "change" && (
            <>
              <div className="field">
                <label htmlFor="config-transfer-delay">Transfer delay, in seconds</label>
                <input
                  id="config-transfer-delay"
                  value={transferDelay}
                  onChange={(event) => setTransferDelay(event.target.value)}
                  inputMode="numeric"
                  autoComplete="off"
                />
                <span className="hint small">
                  {secondsHint(transferDelay)} The network allows{" "}
                  {hasGuardian ? `${delayText(props.transferDelays.minSecs)} to ` : "none to "}
                  {delayText(props.transferDelays.maxSecs)}
                  {hasGuardian ? " for an account with a guardian." : "."}
                </span>
              </div>
              <div className="field">
                <label htmlFor="config-owner-delay">Owner delay, in seconds</label>
                <input
                  id="config-owner-delay"
                  value={ownerDelay}
                  onChange={(event) => setOwnerDelay(event.target.value)}
                  inputMode="numeric"
                  autoComplete="off"
                />
                <span className="hint small">
                  {secondsHint(ownerDelay)} How long a change the owner signs alone waits; at most{" "}
                  {delayText(props.delayParams.maxOwnerDelaySecs)}.
                </span>
              </div>
              <fieldset className="choice">
                <legend>Watchtowers</legend>
                {props.delayParams.watchtowers.length === 0 && <span className="hint small">The network lists none.</span>}
                {props.delayParams.watchtowers.length > MAX_WATCHTOWERS && (
                  <span className="hint small">A config follows at most {MAX_WATCHTOWERS} of them.</span>
                )}
                {props.delayParams.watchtowers.map((address) => (
                  <label key={address}>
                    <input
                      type="checkbox"
                      checked={watchtowers.includes(address)}
                      // A full list takes no more, unless the checks are off.
                      disabled={!props.checksOff && !watchtowers.includes(address) && watchtowers.length >= MAX_WATCHTOWERS}
                      onChange={(event) =>
                        setWatchtowers((previous) =>
                          event.target.checked ? [...previous, address] : previous.filter((each) => each !== address),
                        )
                      }
                    />
                    {props.labelOf(address)}
                  </label>
                ))}
                <span className="hint small">An alert of a watchtower the account follows makes its transfers and changes wait longer.</span>
              </fieldset>
            </>
          )}
          {hasGuardian && (
            <fieldset className="choice">
              <legend>Signed by</legend>
              <label>
                <input type="radio" name="config-signers" checked={signerSet === "both"} onChange={() => setSignerSet("both")} />
                The owner and the guardian: waits the transfer delay, {delayText(definition.transferDelaySeconds)}
              </label>
              <label>
                <input type="radio" name="config-signers" checked={signerSet === "owner"} onChange={() => setSignerSet("owner")} />
                The owner alone: waits the owner delay, {delayText(definition.ownerDelaySeconds)}
              </label>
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
          scheme={props.scheme}
          guardianLabel={props.me.guardian?.label}
          gridSeconds={props.delayParams.timeGridSecs}
          onBack={() => setStep({ kind: "form", error: undefined, busy: false })}
          onConfirm={() => confirm(step.review)}
        />
      )}

      {step.kind === "done" && (
        <>
          <h2 id="config-title">{step.sent.answer.kind === "refused" ? "Not sent" : "Sent"}</h2>
          <div className="step">
            Signed in {(step.sent.signingMs / 1000).toFixed(2)} s with {props.scheme}
          </div>
          {step.sent.answer.kind === "accepted" && <p>{describeSent(step.sent)}. Activity shows it.</p>}
          {step.sent.answer.kind === "unconfirmed" && (
            <p className="note">
              The node&apos;s answer was lost ({step.sent.answer.reason}). The wallet asks for its status, and Activity
              shows whether it lands.
            </p>
          )}
          {step.sent.answer.kind === "refused" && <p className="error">The node refused it: {step.sent.answer.reason}</p>}
          {step.expectation !== undefined && (
            <ChangeAnswer expectation={step.expectation} answer={step.sent.answer} fault={step.sent.fault} />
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
    <div className="overlay" role="dialog" aria-modal="true" aria-labelledby="config-title">
      <div className="sheet">{props.children}</div>
    </div>
  );
}

/** The change the account requested last, as the node shows it. */
export function PendingNote(props: { pending: NonNullable<AccountState["config"]>["pendingChange"]; labelOf: (address: string) => string }) {
  const pending = props.pending;
  if (pending === undefined) return null;
  const lines = describeChange(pending.change, props.labelOf).join(". ");
  if (pending.due) {
    return (
      <p className="note">
        {/* No time: an alert active at the due time holds the change past it, and the node reports no hold once it is due. */}
        In force: {lines}.
      </p>
    );
  }
  const held =
    pending.heldUntil !== undefined && pending.heldUntil > pending.ownDueTime
      ? ` An alert holds it until ${utcTime(pending.heldUntil)}.`
      : "";
  return (
    <p className="note warn">
      A change waits, signed by {signerSetText(pending.signerSet)}: {lines}. It is due at {utcTime(pending.ownDueTime)}.
      {held} Until then the node refuses this account&apos;s transfers.
    </p>
  );
}

function ReviewStep(props: {
  review: Review;
  signing: boolean;
  scheme: string;
  guardianLabel: string | undefined;
  gridSeconds: number;
  onBack: () => void;
  onConfirm: () => void;
}) {
  const { review } = props;
  const preview = review.preview;
  const covered = preview.balanceAfter !== null;
  const unchecked = review.expectation !== undefined;
  const earliestDue = dueTime(review.now, review.delaySeconds, props.gridSeconds);
  return (
    <>
      <h2 id="config-title">Review</h2>
      <div className="step">Step 2 of 2</div>
      <ul className="review-transfers">
        {review.lines.map((line) => (
          <li key={line}>{line}</li>
        ))}
      </ul>
      <p className="note">
        {review.delaySeconds === 0
          ? "It takes effect in the block that includes it at the earliest: an alert of a watchtower the account follows holds it until the alert ends."
          : `It waits ${delayText(review.delaySeconds)} from the block that includes it: due at ${utcTime(earliestDue)} at the earliest. Until then the node refuses this account's transfers.`}{" "}
        It cancels the transfers of this account that wait for their release.
        {review.replaces && " It replaces the change that waits."}
      </p>
      {review.draft.signerSet === "both" && (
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
            {review.draft.nonce} · {review.draft.priority} · {review.draft.signerSet}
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
              : review.draft.signerSet === "both"
                ? "Sign with both keys"
                : "Confirm"}
        </button>
      </div>
    </>
  );
}

/** The node's answer to a change sent with the checks off, against the answer its rules give. */
function ChangeAnswer(props: { expectation: Expectation; answer: SentTransaction["answer"]; fault: string | undefined }) {
  const matches = answerMatches(props.expectation, props.answer);
  const said =
    props.answer.kind === "refused"
      ? (props.answer.code ?? "a refusal the wallet does not know")
      : props.answer.kind === "accepted"
        ? `accepted, in the ${props.answer.where === "included" ? "chain" : props.answer.where}`
        : "no answer";
  return (
    <div className="node-answer">
      <div className="node-answer-head">
        <span className="label">Node&apos;s answer</span>
        <span className={`pill ${matches === true ? "now" : matches === false ? "bad" : "wait"}`}>
          {matches === true ? "As expected" : matches === false ? "Not what the rules say" : "Unknown"}
        </span>
      </div>
      <dl className="facts">
        <dt>Fault</dt>
        <dd>{props.fault ?? "none"}</dd>
        <dt>Expected</dt>
        <dd>{props.expectation.text}</dd>
        <dt>Answered</dt>
        <dd className="mono small">{said}</dd>
      </dl>
    </div>
  );
}

/** The action of `draft` on network `networkId`, at twice the next base price (or 1), as Send prices a payment. */
function actionOf(draft: ChangeDraft, networkId: number, nextBasePrice: string): ActionRequest {
  return {
    network: networkId,
    nonce: draft.nonce,
    price: (BigInt(nextBasePrice) * 2n || 1n).toString(),
    priority: draft.priority,
    signerSet: draft.signerSet,
    action: { kind: "changeDefinition", change: draft.change },
  };
}

/** A whole number of seconds typed in a field, or `undefined` for anything else. */
function parseSeconds(text: string): number | undefined {
  const trimmed = text.trim().replace(/[,_]/g, "");
  if (!/^\d+$/.test(trimmed)) return undefined;
  const seconds = Number(trimmed);
  return Number.isSafeInteger(seconds) ? seconds : undefined;
}

function secondsHint(text: string): string {
  const seconds = parseSeconds(text);
  return seconds === undefined ? "" : `That is ${delayText(seconds)}.`;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
