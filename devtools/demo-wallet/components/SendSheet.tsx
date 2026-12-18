"use client";

import { errorText } from "@/lib/errorText";
import { useState } from "react";

import { type ActiveAccount, type KeyRef, fundedKeyRef, withSender } from "@/lib/accounts";
import { MAX_AMOUNT, describeAmountInputError, formatAmount, offeredPrice, parseAmountInput } from "@/lib/amounts";
import { DELAY_SECONDS, formatDuration } from "@/lib/duration";
import {
  type Expectation,
  FAULTS,
  type FaultContext,
  type FaultId,
  applyFault,
  expectAnswer,
  expectHeld,
  faultUnavailable,
  PENDING_WARNING,
  pendingStop,
  tamperRaw,
} from "@/lib/faults";
import { longestActiveStep } from "@/lib/alerts";
import {
  type AccountState,
  type NodeApi,
  accountIn,
  withOwnerKey,
  type TxStatus,
} from "@/lib/nodeApi";
import { describeRule, sameRule } from "@/lib/policyChange";
import { parseMetadataInput } from "@/lib/metadataInput";
import { parseRecipient, shortAddress } from "@/lib/recipient";
import { type SentTransaction, describeSent } from "@/lib/sentLog";
import {
  type ActionRequest,
  type SigningMode,
  type TransferPreview,
  type TransferRequest,
  paymentAction,
} from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";
import { MAX_TRANSFERS, type TransferDraft, parseTransferLines, totalOf } from "@/lib/transfers";

import { CopyChip } from "./Copy";
import { FaultPicker } from "./FaultPicker";
import { Icon } from "./Icons";
import { NodeAnswer } from "./NodeAnswer";

interface SendSheetProps {
  api: NodeApi;
  signer: SignerClient;
  networkId: number;
  scheme: string;
  schemes: readonly string[];
  numFundedAccounts: number;
  /** The sending account. */
  me: ActiveAccount;
  /** The sending account as last read. */
  myAccount: AccountState;
  /** A submission from this wallet still awaiting inclusion for this account. */
  submission?: Pick<SentTransaction, "nonce" | "status"> | undefined;
  nextBasePrice: string;
  /**
   * Whether the wallet's checks are off: it then sends what it would stop, with a fault put in on
   * purpose if one is picked, and shows the node's answer against the one its rules give.
   */
  checksOff: boolean;
  onClose: () => void;
  onSent: (sent: SentTransaction) => void;
}

/** One transfer as reviewed: its recipient resolved to an address. */
interface ReviewedTransfer {
  recipient: string;
  /** How the person named it: "Account 500", or the short address. */
  label: string;
  amount: string;
}

interface Review {
  transfers: ReviewedTransfer[];
  total: string;
  /** How many of the distinct recipients have no account record yet: each costs gas to create. */
  createdRecords: number;
  combined: boolean;
  request: TransferRequest;
  /** Keep the exact action and signing keys used at review, even across a poll. */
  action: ActionRequest;
  key: KeyRef;
  coSigner: KeyRef | undefined;
  rule: string | undefined;
  signingMode: SigningMode;
  /** The transfer delay in force, in seconds. */
  transferDelaySeconds: number | undefined;
  /**
   * The longest step among the active alerts of the watchtowers the account follows, in
   * seconds: the least its transfers wait from their request; `undefined` when none is active.
   */
  alertStepSeconds: number | undefined;
  preview: TransferPreview;
  /** The fault put in it; "none" with the checks on. */
  fault: FaultId;
  /** The answer the node's rules give it, with the checks off; `undefined` with them on. */
  expectation: Expectation | undefined;
  /** What the wallet's checks would have said of it, with them off. */
  warnings: string[];
}

type Step =
  | { kind: "form"; error: string | undefined; busy: boolean }
  | { kind: "review"; review: Review }
  | { kind: "signing"; review: Review }
  | { kind: "done"; sent: SentTransaction; guardianOnly: boolean; expectation: Expectation | undefined };

const EMPTY_ROW: TransferDraft = { to: "", amount: "" };

/** The send flow: who and how much, one row per transfer, then a review, then sign. */
export function SendSheet(props: SendSheetProps) {
  const [rows, setRows] = useState<TransferDraft[]>([EMPTY_ROW]);
  const [pasting, setPasting] = useState(false);
  const [pasted, setPasted] = useState("");
  const [metadataText, setMetadataText] = useState("");
  const [step, setStep] = useState<Step>({ kind: "form", error: undefined, busy: false });
  const [pickedFault, setFault] = useState<FaultId>("none");
  const fault = props.checksOff ? pickedFault : "none";
  const rules = props.myAccount.policyState.inForce.transferTriplets;
  const [choice, setChoice] = useState<number>();
  const index = choice !== undefined && rules[choice] ? choice : Math.max(0, rules.findIndex(row => row.ownerThreshold <= 1));
  const polledContext: FaultContext = {
    nonce: props.myAccount.nonce,
    balance: props.myAccount.balance,
    nextBasePrice: props.nextBasePrice,
    hasPending: props.submission?.nonce === props.myAccount.nonce,
    guardianRequired: rules[index]?.guardianRequired === true,
    hasRecipient: rows.length > 0,
    transfersBlocked: props.myAccount.policyState.pendingChange !== undefined,
  };

  const setRow = (index: number, row: Partial<TransferDraft>) =>
    setRows((previous) => previous.map((each, at) => (at === index ? { ...each, ...row } : each)));
  const typedTotal = rows.reduce((sum, row) => {
    const parsed = parseAmountInput(row.amount);
    return "amount" in parsed ? sum + BigInt(parsed.amount) : sum;
  }, 0n);

  function usePasted() {
    const parsed = parseTransferLines(pasted);
    if ("error" in parsed) {
      setStep({ kind: "form", error: parsed.error, busy: false });
      return;
    }
    setRows(parsed.rows);
    setPasting(false);
    setStep({ kind: "form", error: undefined, busy: false });
  }

  async function review() {
    const fail = (error: string) => setStep({ kind: "form", error, busy: false });
    // Each row on its own first, so the message names the row.
    const checked: { input: ReturnType<typeof parseRecipient>; amount: string }[] = [];
    for (const [index, row] of rows.entries()) {
      const prefix = rows.length > 1 ? `Transfer ${index + 1}: ` : "";
      const amount = parseAmountInput(row.amount);
      if ("error" in amount) return fail(prefix + describeAmountInputError(amount.error));
      const input = parseRecipient(row.to, props.numFundedAccounts);
      if (input.kind === "invalid") return fail(prefix + input.reason);
      checked.push({ input, amount: amount.amount });
    }
    const metadataInput = parseMetadataInput(metadataText);
    if (metadataInput.kind === "invalid") return fail(metadataInput.reason);
    setStep({ kind: "form", error: undefined, busy: true });
    const warnings: string[] = [];
    try {
      const byAddress = new Map<string, ReviewedTransfer>();
      for (const [index, { input, amount }] of checked.entries()) {
        let recipient: string;
        let label: string;
        if (input.kind === "index") {
          const key = await props.signer.loadKey(
            fundedKeyRef(props.networkId, props.schemes, input.index),
          );
          recipient = key.address;
          label = `Account ${input.index}`;
        } else if (input.kind === "address") {
          recipient = input.address;
          label = shortAddress(recipient);
        } else {
          // Checked above, row by row.
          throw new Error(input.reason);
        }
        if (recipient === props.me.address) {
          const text = `${rows.length > 1 ? `Transfer ${index + 1}: ` : ""}That is this account.`;
          if (!props.checksOff) return fail(text);
          warnings.push(text);
        }
        const previous = byAddress.get(recipient);
        const combined = BigInt(previous?.amount ?? "0") + BigInt(amount);
        if (combined > MAX_AMOUNT) return fail("The combined amount for a recipient is too large.");
        byAddress.set(recipient, { recipient, label: previous?.label ?? label, amount: combined.toString() });
      }
      // Fixed-width lowercase hex sorts in address byte order.
      const recipients = [...byAddress.keys()].sort();
      const transfers = recipients.map((address) => byAddress.get(address)!);
      // The sender read now, not at the last poll: a transfer that landed since would leave the
      // polled nonce behind, and the same transfer signed at it again is the one already sent.
      const guardian = props.me.guardian;
      const accounts = await props.api.accounts([
        props.me.address,
        ...recipients,
      ]);
      const read = (address: string): AccountState => accountIn(accounts, address);
      const mine = read(props.me.address);
      const hasPending = props.submission?.nonce === mine.nonce;
      const pendingError = pendingStop(hasPending, props.checksOff || props.submission?.status !== undefined, warnings);
      if (pendingError !== undefined) return fail(pendingError);
      if (mine.policyState.pendingChange !== undefined) {
        const text =
          "A policy change of this account waits and is not due: the node refuses its transfers until it is.";
        if (!props.checksOff) return fail(text);
        warnings.push(text);
      }
      if (mine.policyState.inForce.guardian !== (guardian?.address ?? null)) {
        return fail("The guardian in force differs from this wallet’s signing keys. Refresh the account.");
      }
      const row = mine.policyState.inForce.transferTriplets[index];
      // A single rule has no choice to invalidate. Always price that one from the fresh read.
      if (!row || ((rules.length > 1 || mine.policyState.inForce.transferTriplets.length > 1)
        && (!rules[index] || !sameRule(row, rules[index])))) {
        return fail("The transfer rule changed. Check the current rules and try again.");
      }
      if (row.ownerThreshold > 1) return fail("This wallet can sign with only one owner key.");
      const signingMode: SigningMode = !row.guardianRequired || fault === "withoutGuardian"
        ? "owner" : row.ownerThreshold === 0 ? "guardian" : "both";
      const key = signingMode === "guardian" ? guardian?.key : props.me.key;
      if (!key || (signingMode === "both" && !guardian?.key)) return fail("This wallet cannot sign with the required guardian.");
      const newRecipients = recipients.filter((address) => !read(address).exists);
      const createdRecords = newRecipients.length;
      const built: TransferRequest = {
        network: props.networkId,
        ...(byAddress.has(props.me.address) ? { allowSelfTransfer: true } : {}),
        nonce: mine.nonce,
        price: offeredPrice(props.nextBasePrice),
        priority: "1",
        transfers: transfers.map((transfer) => ({ recipient: transfer.recipient, amount: transfer.amount })),
        ...(metadataInput.kind === "metadata" ? { metadata: metadataInput.metadata } : {}),
      };
      const context: FaultContext = {
        nonce: mine.nonce,
        balance: mine.balance,
        nextBasePrice: props.nextBasePrice,
        hasPending,
        guardianRequired: row.guardianRequired,
        hasRecipient: transfers.length > 0,
        transfersBlocked: mine.policyState.pendingChange !== undefined,
      };
      const unavailable = faultUnavailable(fault, context);
      if (unavailable !== undefined) return fail(unavailable);
      const request = applyFault(fault, built, context);
      // An active alert of a watchtower the account follows makes its transfers wait, whatever
      // its transfer delay: the signer prices them so. Otherwise the signer reads whether they
      // wait from the policy in force.
      const alertStepSeconds = await followedAlertStep(props.api, mine);
      const payment = paymentAction(request, signingMode, index);
      const action = signingMode === "guardian" ? { ...payment, sender: props.me.address } : withSender(props.me, payment);
      const preview = await props.signer.previewAction(key, action, {
        policy: withOwnerKey(mine.policyState.inForce, props.me.keySlot),
        newRecipients,
        ...(alertStepSeconds === undefined ? {} : { waits: true }),
        basePrice: props.nextBasePrice,
        balance: mine.balance,
      });

      // The review shows the transfers as signed, the fault's amount included.
      const reviewed = transfers.map((transfer, index) => ({
        ...transfer,
        amount: request.transfers[index]?.amount ?? transfer.amount,
      }));
      setStep({
        kind: "review",
        review: {
          transfers: reviewed,
          total: totalOf(reviewed.map((transfer) => transfer.amount)).toString(),
          createdRecords,
          combined: transfers.length < checked.length,
          request,
          signingMode,
          action, key, coSigner: signingMode === "both" ? guardian?.key : undefined,
          rule: rules.length > 1 ? describeRule(row) : undefined,
          transferDelaySeconds: DELAY_SECONDS[row.delay],
          alertStepSeconds,
          preview,
          fault,
          expectation: props.checksOff
            ? expectAnswer(fault, request, context, preview)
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
      const signed = await props.signer.signAction(review.key, review.action, review.coSigner);
      const expectation = await heldExpectation(props.api, review, signed.hash);
      // Internal errors and missing replies both leave the submission unconfirmed.
      // Stamped before the request: a block can land, and the poll see it, while it is under way.
      const sentAt = Date.now();
      const answer = await props.api.submitSigned(tamperRaw(review.fault, signed.raw), signed.hash);
      const sent: SentTransaction = {
        kind: "transfer",
        hash: signed.hash,
        fromLabel: props.me.label,
        from: props.me.address,
        nonce: review.request.nonce,
        transfers: review.transfers.map((transfer) => ({ to: transfer.recipient, amount: transfer.amount })),
        amount: review.total,
        gas: review.preview.gas,
        maxFee: review.preview.maxFee,
        sentAt,
        signingMs: Math.round(signed.signingMs),
        answer,
        status: undefined,
        fault: review.fault === "none" ? undefined : FAULTS.find((each) => each.id === review.fault)?.label,
        ...(review.preview.waits ? { waits: true } : {}),
        ...(review.signingMode === "both" ? { coSignedBy: props.me.guardian?.label } : {}),
      };
      props.onSent(sent);
      // Only submission can tell us the node already held this body outside the pool.
      const verdict = expectation !== undefined && answer.kind === "accepted" && answer.where === "waiting"
        ? expectHeld(review.fault, expectation, "waiting")
        : expectation;
      setStep({ kind: "done", sent, guardianOnly: review.signingMode === "guardian", expectation: verdict });
    } catch (error) {
      setStep({ kind: "form", error: errorText(error), busy: false });
    }
  }

  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-labelledby="send-title">
      <div className="sheet">
        {step.kind === "form" && (
          <>
            <h2 id="send-title">Send</h2>
            <div className="step">Step 1 of 2</div>
            {polledContext.hasPending && (
              <p className="note">
                {PENDING_WARNING}
                {props.checksOff && " The checks are off: you can send anyway."}
              </p>
            )}
            {rules.length > 1 && <div className="field">
              <label htmlFor="transfer-rule">Transfer rule</label>
              <select id="transfer-rule" disabled={step.busy} value={index} onChange={e => setChoice(Number(e.target.value))}>
                {rules.map((row, i) => <option key={i} value={i} disabled={row.ownerThreshold > 1}>
                  {i + 1} · {describeRule(row)}
                </option>)}
              </select>
            </div>}
            {pasting ? (
              <div className="field">
                <label htmlFor="send-paste">Transfers, one per line</label>
                <textarea
                  id="send-paste"
                  className="paste"
                  rows={6}
                  value={pasted}
                  onChange={(event) => setPasted(event.target.value)}
                  placeholder={"500, 1000\n0x0f94…92d3, 250000"}
                  spellCheck={false}
                />
                <span className="hint">
                  A funded index or an address, then an amount in base units. Up to {MAX_TRANSFERS} lines.
                </span>
              </div>
            ) : rows.length === 0 ? (
              <p className="note">No recipients. Inclusion advances the nonce and charges the fee.</p>
            ) : (
              rows.map((row, index) => (
                <div key={index} className="transfer-row">
                  <div className="field">
                    {index === 0 && <label htmlFor="send-to-0">To</label>}
                    <input
                      id={`send-to-${index}`}
                      aria-label={index === 0 ? undefined : `To, transfer ${index + 1}`}
                      value={row.to}
                      onChange={(event) => setRow(index, { to: event.target.value })}
                      placeholder="500, or 0x and 64 hex digits"
                      autoComplete="off"
                      spellCheck={false}
                    />
                  </div>
                  <div className="field">
                    {index === 0 && <label htmlFor="send-amount-0">Amount</label>}
                    <input
                      id={`send-amount-${index}`}
                      aria-label={index === 0 ? undefined : `Amount, transfer ${index + 1}`}
                      value={row.amount}
                      onChange={(event) => setRow(index, { amount: event.target.value })}
                      placeholder="250,000"
                      inputMode="numeric"
                      autoComplete="off"
                    />
                  </div>
                  <button
                    type="button"
                    className="icon-btn"
                    aria-label={`Remove transfer ${index + 1}`}
                    onClick={() => {
                      setRows((previous) => previous.filter((_, at) => at !== index));
                      setStep({ kind: "form", error: undefined, busy: false });
                    }}
                    disabled={step.busy}
                  >
                    <Icon name="x" size={14} />
                  </button>
                </div>
              ))
            )}
            <div className="transfer-tools">
              {pasting ? (
                <>
                  <button type="button" className="btn" onClick={usePasted}>
                    Use these
                  </button>
                  <button type="button" className="btn link" onClick={() => setPasting(false)}>
                    Back to the rows
                  </button>
                </>
              ) : (
                <>
                  <button
                    type="button"
                    className="btn"
                    disabled={rows.length >= MAX_TRANSFERS}
                    onClick={() => setRows((previous) => [...previous, EMPTY_ROW])}
                  >
                    <Icon name="plus" size={14} />
                    Add recipient
                  </button>
                  <button
                    type="button"
                    className="btn link"
                    onClick={() => {
                      setPasted(rows.filter((row) => row.to !== "" || row.amount !== "").map((row) => `${row.to}, ${row.amount}`).join("\n"));
                      setPasting(true);
                    }}
                  >
                    Paste a list
                  </button>
                </>
              )}
            </div>
            <span className="hint small">
              {rows.length > 1 ? `${rows.length} transfers, ${formatAmount(typedTotal)} in all. ` : ""}
              In base units. Available: {formatAmount(props.myAccount.balance)}. One transaction holds up to{" "}
              {MAX_TRANSFERS} transfers.
            </span>
            {!pasting && (
              <div className="field">
                <label htmlFor="send-metadata">Metadata, optional</label>
                <input
                  id="send-metadata"
                  value={metadataText}
                  onChange={(event) => setMetadataText(event.target.value)}
                  placeholder="0x and 64 hex digits"
                  autoComplete="off"
                  spellCheck={false}
                />
                <span className="hint small">
                  32 bytes no rule of the node reads. Signed, and public in the chain.
                </span>
              </div>
            )}
            {props.checksOff && !pasting && (
              <FaultPicker
                faults={FAULTS}
                fault={pickedFault}
                unavailable={(id) => faultUnavailable(id, polledContext)}
                onChange={setFault}
              />
            )}
            {step.error !== undefined && <p className="error">{step.error}</p>}
            <div className="sheet-actions">
              <button className="btn" onClick={props.onClose}>
                Cancel
              </button>
              <button
                className="btn primary big"
                onClick={review}
                disabled={step.busy || pasting || (polledContext.hasPending && props.submission?.status === undefined && !props.checksOff)}
              >
                {step.busy ? "Checking…" : "Review"}
              </button>
            </div>
          </>
        )}

        {(step.kind === "review" || step.kind === "signing") && (
          <ReviewStep
            review={step.review}
            nextBasePrice={props.nextBasePrice}
            signing={step.kind === "signing"}
            scheme={step.review.signingMode === "guardian" ? "guardian key" : props.scheme}
            guardianLabel={props.me.guardian?.label}
            onBack={() => setStep({ kind: "form", error: undefined, busy: false })}
            onConfirm={() => confirm(step.review)}
          />
        )}

        {step.kind === "done" && (
          <>
            <h2 id="send-title">{step.sent.answer.kind === "refused" ? "Not sent" : "Sent"}</h2>
            <div className="step">
              Signed in {(step.sent.signingMs / 1000).toFixed(2)} s with {step.guardianOnly ? "guardian key" : props.scheme}
            </div>
            {step.sent.answer.kind === "accepted" && (
              <p>
                {describeSent(step.sent)}.
                {step.sent.answer.where !== "included" && " Activity shows it until a block includes it."}
              </p>
            )}
            {step.sent.answer.kind === "unconfirmed" && (
              <p className="note">
                Submission is unconfirmed ({step.sent.answer.reason}). The wallet checks its status, and Activity
                shows whether it lands.
              </p>
            )}
            {step.sent.answer.kind === "refused" && (
              <p className="error">The node refused it: {step.sent.answer.reason}</p>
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
      </div>
    </div>
  );
}

/**
 * The review's expectation once `hash` is known: an included body is the same transaction. Read
 * only with the checks off; a failed read leaves the expectation as it was.
 */
async function heldExpectation(api: NodeApi, review: Review, hash: string): Promise<Expectation | undefined> {
  if (review.expectation === undefined) return undefined;
  const status = (await api.statuses([hash]).catch(() => new Map<string, TxStatus>())).get(hash);
  return status === undefined || status.kind === "absent"
    ? review.expectation
    : expectHeld(review.fault, review.expectation, status.kind);
}

function ReviewStep(props: {
  review: Review;
  nextBasePrice: string;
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
  const many = review.transfers.length > 1;
  return (
    <>
      <h2 id="send-title">Review</h2>
      <div className="step">Step 2 of 2</div>
      <div className="big-amount">{formatAmount(review.total)}</div>
      {review.transfers.length === 0 ? (
        <p>No recipients. Inclusion uses nonce {review.request.nonce} and charges the fee.</p>
      ) : many ? (
        <ul className="review-transfers">
          {review.transfers.map((transfer, index) => (
            <li key={`${transfer.recipient}-${index}`}>
              <span>{transfer.label}</span>
              <CopyChip value={transfer.recipient} what={`recipient ${index + 1} address`} />
              <span className="spacer" />
              <span className="num">{formatAmount(transfer.amount)}</span>
            </li>
          ))}
        </ul>
      ) : (
        <p>
          To {review.transfers[0]?.label}{" "}
          <span className="mono small">{shortAddress(review.transfers[0]?.recipient ?? "")}</span>
        </p>
      )}
      {review.combined && <p className="note">Amounts for repeated recipients have been combined.</p>}
      {review.rule && <p>Transfer rule · {review.rule}</p>}
      {review.signingMode === "guardian" && <p className="note">Only the guardian, {props.guardianLabel}, signs this payment.</p>}
      <p className="note">{timingText(review, many)}</p>
      {review.signingMode === "both" && (
        <p className="note">
          Signed by this account&apos;s key and co-signed by its guardian, {props.guardianLabel}, whose key this wallet
          derives: anyone can, on a devnet.
        </p>
      )}
      <dl className="facts">
        <dt>Fee, at most</dt>
        <dd>{formatAmount(preview.maxFee)}</dd>
        {preview.burnedAtBasePrice !== null && preview.tipAtBasePrice !== null && (
          <>
            <dt className="small">At base price {props.nextBasePrice}</dt>
            <dd className="small">
              {formatAmount(preview.burnedAtBasePrice)} burned, {formatAmount(preview.tipAtBasePrice)} to the producer
            </dd>
          </>
        )}
        <dt className="small">Gas</dt>
        <dd className="small">
          {formatAmount(String(preview.gas))}
          {review.createdRecords === 1
            ? ", 20,000 of it for a new account"
            : review.createdRecords > 1
              ? `, ${formatAmount(String(review.createdRecords * 20_000))} of it for ${review.createdRecords} new accounts`
              : ""}
        </dd>
        <dt>{preview.waits ? "Balance after fee" : "Balance after"}</dt>
        <dd>{covered ? formatAmount(preview.balanceAfter ?? "0") : "Not enough"}</dd>
        {review.request.metadata !== undefined && (
          <>
            <dt className="small">Metadata</dt>
            <dd className="small mono">{review.request.metadata}</dd>
          </>
        )}
      </dl>
      {!covered && (
        <p className={unchecked ? "note warn" : "error"}>
          {preview.waits
            ? `The balance does not cover a fee of up to ${formatAmount(preview.maxFee)}.`
            : `The balance does not cover ${formatAmount(preview.totalAmount)} plus a fee of up to ${formatAmount(preview.maxFee)}.`}
        </p>
      )}
      {preview.waits && preview.balanceAfter !== null && BigInt(preview.balanceAfter) < BigInt(preview.totalAmount) && (
        <p className="note warn">You can send now. Fund the account before release or the payment will fail.</p>
      )}
      {review.warnings.map((warning) => (
        <p key={warning} className="note warn">
          {warning}
        </p>
      ))}
      {review.expectation !== undefined && (
        <dl className="facts unchecked">
          <dt>Fault</dt>
          <dd>{FAULTS.find((fault) => fault.id === review.fault)?.label}</dd>
          <dt>Nonce, prices</dt>
          <dd className="num">
            {review.request.nonce} · {review.request.price} · {review.request.priority}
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
              : review.signingMode === "both"
                ? "Sign with both keys"
                : "Confirm"}
        </button>
      </div>
    </>
  );
}

/** When the transfers are paid: in the next block, or after the account's transfer delay. */
function timingText(review: Review, many: boolean): string {
  const subject = many ? "These transfers" : "This transfer";
  if (!review.preview.waits) {
    if (review.transfers.length === 0) return "There is no transfer delay.";
    return `${subject} ${many ? "are" : "is"} paid in the next block, in one transaction: this account has no transfer delay.`;
  }
  // The alert names the wait only when its step is longer than the transfer delay.
  const delay =
    review.alertStepSeconds !== undefined && review.alertStepSeconds > (review.transferDelaySeconds ?? 0)
      ? `at least ${formatDuration(review.alertStepSeconds)}: a watchtower this account follows raised an alert`
      : review.transferDelaySeconds === undefined
        ? "its transfer delay"
        : `its transfer delay, ${formatDuration(review.transferDelaySeconds)}`;
  if (review.transfers.length === 0) return `The transfer still waits out ${delay}. Release costs nothing extra.`;
  return `${subject} wait${many ? "" : "s"} out ${delay}. You pay the fee now. The account must cover the payment at release. A policy change before then cancels ${many ? "them" : "it"}.`;
}

/**
 * The longest step among the alerts, active at the head `account` was read at, of the watchtowers
 * it follows; `undefined` when none is active.
 */
async function followedAlertStep(
  api: NodeApi,
  account: AccountState,
): Promise<number | undefined> {
  const policyState = account.policyState;
  if (policyState.inForce.watchers.length === 0) return undefined;
  const towers = await api.accounts(policyState.inForce.watchers);
  const alerts = policyState.inForce.watchers.map((address) => accountIn(towers, address).alert);
  return longestActiveStep(alerts);
}

