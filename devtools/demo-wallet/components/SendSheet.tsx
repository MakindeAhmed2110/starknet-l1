"use client";

import { errorText } from "@/lib/errorText";
import { useState } from "react";

import { type ActiveAccount, fundedKeyRef } from "@/lib/accounts";
import { describeAmountInputError, formatAmount, offeredPrice, parseAmountInput } from "@/lib/amounts";
import { formatDuration } from "@/lib/duration";
import {
  type Expectation,
  FAULTS,
  type FaultContext,
  type FaultId,
  applyFault,
  expectAnswer,
  expectHeld,
  faultUnavailable,
  poolStop,
  tamperRaw,
} from "@/lib/faults";
import { longestActiveStep } from "@/lib/alerts";
import {
  type AccountState,
  type DelayParams,
  type NodeApi,
  accountIn,
  type TransferDelays,
  type TxStatus,
} from "@/lib/nodeApi";
import { parseMetadataInput } from "@/lib/metadataInput";
import { parseRecipient, shortAddress } from "@/lib/recipient";
import { type SentTransaction, describeSent } from "@/lib/sentLog";
import {
  type DefinitionView,
  type SignerSetName,
  type TransferPreview,
  type TransferRequest,
  paymentAction,
} from "@/lib/signer/protocol";
import type { SignerClient } from "@/lib/signer/signerClient";
import { MAX_TRANSFERS, type TransferDraft, parseTransferLines, repeatedRecipients, totalOf } from "@/lib/transfers";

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
  /** The network's block interval, in seconds, part of some funded accounts' addresses; `undefined` if the node reports none. */
  blockIntervalSecs: number | undefined;
  /** The network's transfer delays, part of some funded accounts' addresses; `undefined` if the node reports none. */
  transferDelays: TransferDelays | undefined;
  /** The network's delay parameters, for the alert steps; `undefined` if the node reports none. */
  delayParams?: DelayParams | undefined;
  numFundedAccounts: number;
  /** The sending account. */
  me: ActiveAccount;
  /** The sending account as last read. */
  myAccount: AccountState;
  nextBasePrice: string;
  /** Why the account cannot send now; `undefined` when it can. With the checks off it is a warning. */
  blockedReason: string | undefined;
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
  /** The labels of recipients named more than once. */
  repeated: string[];
  request: TransferRequest;
  /** Who signs: the owner, or the owner and the account's guardian. */
  signerSet: SignerSetName;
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
  | { kind: "done"; sent: SentTransaction; expectation: Expectation | undefined };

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
  const polledContext: FaultContext = {
    nonce: props.myAccount.nonce,
    balance: props.myAccount.balance,
    nextBasePrice: props.nextBasePrice,
    // The node's pool transaction, as the review reads it: an open transfer of the wallet's may
    // be lost or waiting, out of the pool.
    hasPoolTx: props.myAccount.poolTx !== undefined,
    hasGuardian: props.me.guardian !== undefined,
    transfersBlocked: props.myAccount.config?.transfersBlocked === true,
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
      const transfers: ReviewedTransfer[] = [];
      for (const [index, { input, amount }] of checked.entries()) {
        let recipient: string;
        let label: string;
        if (input.kind === "index") {
          const key = await props.signer.loadKey(
            fundedKeyRef(props.networkId, props.schemes, input.index, props.blockIntervalSecs, props.transferDelays),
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
        transfers.push({ recipient, label, amount });
      }
      const distinct = [...new Set(transfers.map((transfer) => transfer.recipient))];
      // The sender read now, not at the last poll: a transfer that landed since would leave the
      // polled nonce behind, and the same transfer signed at it again is the one already sent.
      const guardian = props.me.guardian;
      const accounts = await props.api.accounts([
        props.me.address,
        ...distinct,
        ...(guardian === undefined ? [] : [guardian.address]),
      ]);
      const read = (address: string): AccountState => accountIn(accounts, address);
      const mine = read(props.me.address);
      const poolError = poolStop(mine, props.checksOff, warnings);
      if (poolError !== undefined) return fail(poolError);
      if (mine.config?.transfersBlocked === true) {
        const text =
          "A config change of this account waits and is not due: the node refuses its transfers until it is.";
        if (!props.checksOff) return fail(text);
        warnings.push(text);
      }
      if (mine.config && mine.config.inForce.guardian !== (guardian?.address ?? null)) {
        return fail("The guardian in force differs from this wallet’s signing keys. Refresh the account.");
      }
      const signerSet: SignerSetName = guardian !== undefined && fault !== "withoutGuardian" ? "both" : "owner";
      let guardianDefinition: DefinitionView | undefined;
      if (signerSet === "both" && guardian !== undefined) {
        if (guardian.key === undefined) {
          return fail(`This account's guardian is ${guardian.label}, whose key this wallet cannot derive.`);
        }
        guardianDefinition = read(guardian.address).config?.inForce;
        if (guardianDefinition === undefined) {
          return fail(`The node did not return a config for ${guardian.label}.`);
        }
      }
      // Gas creates a record once per distinct recipient without one, however often it is paid.
      const newRecipients = distinct.filter((address) => !read(address).exists);
      const createdRecords = newRecipients.length;
      const built: TransferRequest = {
        network: props.networkId,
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
        hasPoolTx: mine.poolTx !== undefined,
        hasGuardian: guardian !== undefined,
        transfersBlocked: mine.config?.transfersBlocked === true,
      };
      const unavailable = faultUnavailable(fault, context);
      if (unavailable !== undefined) return fail(unavailable);
      const request = applyFault(fault, built, context);
      // An active alert of a watchtower the account follows makes its transfers wait, whatever
      // its transfer delay: the signer prices them so. Otherwise the signer reads whether they
      // wait from the config in force.
      const alertStepSeconds = await followedAlertStep(props.api, mine, props.delayParams);
      const preview = await props.signer.previewAction(props.me.key, paymentAction(request, signerSet), {
        definition: mine.config?.inForce,
        guardianDefinition,
        newRecipients,
        ...(alertStepSeconds === undefined ? {} : { waits: true }),
        basePrice: props.nextBasePrice,
        balance: mine.balance,
      });

      const labelOf = new Map(transfers.map((transfer) => [transfer.recipient, transfer.label]));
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
          repeated: repeatedRecipients(transfers.map((transfer) => transfer.recipient)).map(
            (recipient) => labelOf.get(recipient) ?? shortAddress(recipient),
          ),
          request,
          signerSet,
          transferDelaySeconds: mine.config?.inForce.transferDelaySeconds,
          alertStepSeconds,
          preview,
          fault,
          expectation: props.checksOff
            ? expectAnswer(fault, request, context, preview.balanceAfter !== null)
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
      const signed = await props.signer.signAction(
        props.me.key,
        paymentAction(review.request, review.signerSet),
        review.signerSet === "both" ? props.me.guardian?.key : undefined,
      );
      const expectation = review.expectation !== undefined && props.myAccount.poolTx === signed.hash
        ? expectHeld(review.fault, review.expectation, "pool")
        : await heldExpectation(props.api, review, signed.hash);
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
        ...(review.signerSet === "both" ? { coSignedBy: props.me.guardian?.label } : {}),
      };
      props.onSent(sent);
      // Only submission can tell us the node already held this body outside the pool.
      const verdict = expectation !== undefined && answer.kind === "accepted" && answer.where === "waiting"
        ? expectHeld(review.fault, expectation, "waiting")
        : expectation;
      setStep({ kind: "done", sent, expectation: verdict });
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
            {props.blockedReason !== undefined && (
              <p className="note">
                {props.blockedReason}
                {props.checksOff && " The checks are off: you can send anyway."}
              </p>
            )}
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
                  {rows.length > 1 && (
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={`Remove transfer ${index + 1}`}
                      onClick={() => setRows((previous) => previous.filter((_, at) => at !== index))}
                    >
                      <Icon name="x" size={14} />
                    </button>
                  )}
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
                disabled={step.busy || pasting || (props.blockedReason !== undefined && !props.checksOff)}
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
            scheme={props.scheme}
            guardianLabel={props.me.guardian?.label}
            onBack={() => setStep({ kind: "form", error: undefined, busy: false })}
            onConfirm={() => confirm(step.review)}
          />
        )}

        {step.kind === "done" && (
          <>
            <h2 id="send-title">{step.sent.answer.kind === "refused" ? "Not sent" : "Sent"}</h2>
            <div className="step">
              Signed in {(step.sent.signingMs / 1000).toFixed(2)} s with {props.scheme}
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
      {many ? (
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
      {review.repeated.length > 0 && (
        <p className="note">
          {review.repeated.join(", ")} {review.repeated.length === 1 ? "appears" : "appear"} more than once. The chain
          allows it: each transfer is paid on its own.
        </p>
      )}
      <p className="note">{timingText(review, many)}</p>
      {review.signerSet === "both" && (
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
        <dt>Balance after</dt>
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
          The balance does not cover {formatAmount(preview.totalAmount)} plus a fee of up to{" "}
          {formatAmount(preview.maxFee)}.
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
              : review.signerSet === "both"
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
    return `${subject} ${many ? "are" : "is"} paid in the next block, in one transaction: this account has no transfer delay.`;
  }
  // The alert names the wait only when its step is longer than the transfer delay.
  const delay =
    review.alertStepSeconds !== undefined && review.alertStepSeconds > (review.transferDelaySeconds ?? 0)
      ? `at least ${formatDuration(review.alertStepSeconds)}: a watchtower this account follows raised an alert`
      : review.transferDelaySeconds === undefined
        ? "its transfer delay"
        : `its transfer delay, ${formatDuration(review.transferDelaySeconds)}`;
  return `${subject} wait${many ? "" : "s"} out ${delay}, and a block then pays ${many ? "them" : "it"}. The fee is paid now; the balance must cover the amounts now and at the release. A config change before then cancels ${many ? "them" : "it"}.`;
}

/**
 * The longest step among the alerts, active at the tip `account` was read at, of the watchtowers
 * it follows; `undefined` when none is, or the network reports no delay parameters.
 */
async function followedAlertStep(
  api: NodeApi,
  account: AccountState,
  delayParams: DelayParams | undefined,
): Promise<number | undefined> {
  const config = account.config;
  if (config === undefined || delayParams === undefined || config.inForce.watchtowers.length === 0) return undefined;
  const towers = await api.accounts(config.inForce.watchtowers);
  const alerts = config.inForce.watchtowers.map((address) => accountIn(towers, address).alert);
  return longestActiveStep(alerts, config.timestamp, delayParams);
}

