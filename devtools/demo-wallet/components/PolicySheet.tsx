"use client";

import { type GuardianWallet, type SigningPlan, prepareSigning } from "@/lib/guardian";
import { GuardianSettings } from "./GuardianSettings";
import { SigningActions } from "./GuardianSigning";

import { errorText } from "@/lib/errorText";
import { useEffect, useRef, useState } from "react";

import {
  type ActiveAccount,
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
  MAX_TEST_THRESHOLD,
  type ChangeContext,
  type ChangeDraft,
  type ChangeFaultId,
  applyChangeFault,
  brokenChangeRule,
  changeFaultUnavailable,
  changeFrom,
  describeChange,
  describeRule,
  comparePolicies,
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
import { PolicyComparison } from "./PolicyComparison";
import { RuleList, type RuleEdit, type RuleKind } from "./RuleList";
import { Watchtowers } from "./Watchtowers";
import { FaultPicker } from "./FaultPicker";
import { NodeAnswer } from "./NodeAnswer";

interface PolicySheetProps {
  guardians?: GuardianWallet | undefined;
  api: NodeApi;
  signer: SignerClient;
  networkId: number;
  /** The account's scheme, which a new key is of unless another is picked. */
  scheme: string;
  /** The schemes the network accepts, which a new key may be of. */
  schemes: string[];
  timestamp: number;
  guardianChoices?: string[];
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
  plan: SigningPlan;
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
  /** The scheme of `key`, which the review and the sent line name. */
  signingScheme: string;
  /** The key the change makes the account's one key, for a key rotation. */
  newKey: { scheme: string; seed: string } | undefined;
}

type Step =
  | { kind: "form"; error: string | undefined; busy: boolean }
  | { kind: "rejected"; before: PolicyView; after: PolicyView; reason: string }
  | { kind: "review"; review: Review }
  | { kind: "signing"; review: Review }
  | {
      kind: "done";
      sent: SentTransaction;
      expectation: Expectation | undefined;
      newKey: boolean;
      signingScheme: string;
    };

export function PolicySheet(props: PolicySheetProps) {
  // A test draft (including a review already in progress) must not survive turning checks back on.
  return <PolicyEditor key={String(props.checksOff)} {...props} />;
}

function PolicyEditor(props: PolicySheetProps) {
  const policyState = props.myAccount.policyState;
  const inForce = withOwnerKey(policyState.inForce, props.me.keySlot);
  const [section, setSection] = useState<Section>("Rules");
  const [kind, setKind] = useState<RuleKind>("transferTriplets");
  const [editing, setEditing] = useState<RuleEdit>();
  const [info, setInfo] = useState(false);
  const [guardianQuery, setGuardianQuery] = useState("");
  const [picking, setPicking] = useState(false);
  const [choosing, setChoosing] = useState(false);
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
    setGuardianQuery("");
    setPicking(false);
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
  const firstChange = form.changePolicyTriplets[0];
  const locked =
    !firstChange ||
    (recovery
      ? !props.checksOff && form.changePolicyTriplets.every(isRecoveryRow)
      : (!props.checksOff && form.guardian === null) || form.changePolicyTriplets.length >= MAX_TRIPLETS);
  const guardian = form.guardian === null ? null : labelOf(form.guardian);
  function recoveryHint() {
    if (!firstChange) return "Add a policy rule first. Recovery uses its delay.";
    if (guardian === null) return "Needs a guardian, which this account does not have.";
    if (locked) {
      return recovery
        ? "Add an owner rule before removing guardian recovery."
        : "Free a policy rule slot to enable recovery.";
    }
    if (recovery) {
      const delays = form.changePolicyTriplets.filter(isRecoveryRow).map((row) => delayText(row.delay));
      return `${guardian} can change the policy alone, including replacing keys. Recovery delay is ${delays.join(", ")}. Turning this off removes all guardian-only policy rules.`;
    }
    return policy.changePolicyTriplets.some(isRecoveryRow)
      ? "This change removes the recovery rule."
      : `Let ${guardian} change the policy alone, including replacing keys. Adds a policy rule with the first rule’s delay.`;
  }
  // The new public key is generated only when the user reviews the draft.
  const changes = comparePolicies(policy, edited).count + Number(mode === "change" && rotate);
  const incomplete = mode === "change" && !!query.trim();
  const unfinishedGuardian = mode === "change" && (picking || !!guardianQuery.trim());
  const rotationConflict =
    !props.checksOff &&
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
      if (props.checksOff) {
        const reason = await props.signer.checkPolicy(draft.proposedPolicy);
        if (reason !== null) {
          return setStep({ kind: "rejected", before: policy, after: draft.proposedPolicy, reason });
        }
      }
      const broken = brokenChangeRule(draft, context);
      if (broken) {
        if (!props.checksOff) return fail(broken.text);
        warnings.push(broken.text);
      }
      if (props.guardians && mode === "change" && !props.checksOff && proposedPolicy.guardian &&
          (proposedPolicy.guardian !== policy.guardian ||
           proposedPolicy.transferTriplets.some((row) => row.guardianRequired) ||
           proposedPolicy.changePolicyTriplets.some((row) => row.guardianRequired))) {
        await props.guardians.resolve(proposedPolicy.guardian);
      }
      const request = withSender(props.me, actionOf(draft, props.networkId, props.nextBasePrice));
      const plan = await prepareSigning(props, mine, request);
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
          plan,
          signingScheme: props.scheme,
          newKey,
        },
      });
    } catch (error) {
      fail(errorText(error));
    }
  }

  async function confirm(review: Review, approval?: string) {
    setStep({ kind: "signing", review });
    try {
      const signed = await review.plan.sign(approval);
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
        ...(review.draft.signingMode === "both" ? { coSignedBy: review.plan.guardian?.label } : {}),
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
                  <dd>{policy.guardian ? labelOf(policy.guardian) : "None"}</dd>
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
                  disabled={!!editing || choosing}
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
                  checksOff={props.checksOff}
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
                  <GuardianSettings
                    wallet={props.guardians} me={props.me} form={form} checksOff={props.checksOff}
                    choices={props.guardianChoices ?? props.watcherChoices} numFunded={props.numFundedAccounts}
                    resolveIndex={resolveIndex} labelOf={labelOf}
                    onChange={(patch) => setForm((previous) => ({ ...previous, ...patch }))}
                    onRules={(kind) => { setKind(kind); navigate("Rules"); }}
                    query={guardianQuery} setQuery={setGuardianQuery} picking={picking} setPicking={setPicking}
                    busy={choosing} setBusy={setChoosing}
                  />
                  <div className="security">
                    <label className="security-row">
                      <span>
                        <strong>Guardian recovery</strong>
                        <span className="hint">{recoveryHint()}</span>
                      </span>
                      <input
                        type="checkbox"
                        role="switch"
                        aria-label="Guardian recovery"
                        disabled={locked}
                        checked={recovery}
                        onChange={(e) => {
                          if (!firstChange) return;
                          setForm({
                            ...form,
                            changePolicyTriplets: withRecoveryRow(edited, e.target.checked, firstChange.delay).changePolicyTriplets,
                          });
                        }}
                      />
                    </label>
                  </div>
                  <details className="more" open={props.checksOff || rotate || !form.guardian}>
                    <summary>Alerts &amp; signing key <Icon name="down" size={14} /></summary>
                    <div className="security">
                      {props.checksOff ? (
                        <>
                          <p className="hint">Off disables a role. Choose 0 to test a zero threshold.</p>
                          <RoleThreshold
                            label="Watcher threshold"
                            hint="Signatures to send a watchtower alert."
                            value={form.thresholdAsWatcher}
                            onChange={(thresholdAsWatcher) => setForm({ ...form, thresholdAsWatcher })}
                          />
                          <RoleThreshold
                            label="Guardian threshold"
                            hint="Signatures when this account guards another account."
                            value={form.thresholdAsGuardian}
                            onChange={(thresholdAsGuardian) => setForm({ ...form, thresholdAsGuardian })}
                          />
                        </>
                      ) : (
                        <label className="security-row">
                          <span>
                            <strong>Send alerts</strong>
                            <span className="hint">Let this account send watchtower alerts.</span>
                          </span>
                          <input
                            type="checkbox"
                            role="switch"
                            aria-label="Send alerts"
                            checked={form.thresholdAsWatcher !== null}
                            onChange={(e) =>
                              setForm({ ...form, thresholdAsWatcher: e.target.checked ? (policy.thresholdAsWatcher ?? 1) : null })
                            }
                          />
                        </label>
                      )}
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
                    </div>
                  </details>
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
                  {unfinishedGuardian && section !== "Security" && (
                    <button className="btn link" onClick={() => navigate("Security")}>Finish choosing a guardian</button>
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
                  step.busy || choosing || unfinishedGuardian || incomplete || rotationConflict || (mode === "change" && !changes && !props.checksOff)
                }
              >
                {step.busy ? "Checking…" : mode === "cancel" ? "Review cancellation" : "Review changes"}
              </button>
            </footer>
          )}
        </div>
      )}

      {step.kind === "rejected" && (
        <>
          <PolicyComparison
            account={props.me.label}
            cancelOnly={false}
            before={step.before}
            after={step.after}
            labelOf={labelOf}
          />
          <div className="note warn policy-warning" role="alert">
            <Icon name="alert" size={17} />
            <div>
              <strong>Rejected by the protocol</strong>
              <p>{step.reason}</p>
              <p>Checked locally with the node’s policy rules. Nothing was signed or sent.</p>
            </div>
          </div>
          <div className="sheet-actions">
            <button className="btn" onClick={props.onClose}>Close</button>
            <button className="btn primary" onClick={() => navigate(section)}>Edit policy</button>
          </div>
        </>
      )}

      {(step.kind === "review" || step.kind === "signing") && (
        <ReviewStep
          review={step.review}
          account={props.me.label}
          labelOf={labelOf}
          signing={step.kind === "signing"}
          scheme={step.review.signingScheme}
          onBack={() => setStep({ kind: "form", error: undefined, busy: false })}
          onConfirm={(approval) => confirm(step.review, approval)}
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

function RoleThreshold(props: {
  label: string;
  hint: string;
  value: number | null;
  onChange: (value: number | null) => void;
}) {
  return (
    <label className="security-row">
      <span>
        <strong>{props.label}</strong>
        <span className="hint">{props.hint}</span>
      </span>
      <span className="field">
        <span className="select-wrap">
          <select
            aria-label={props.label}
            value={props.value ?? ""}
            onChange={(event) => props.onChange(event.target.value === "" ? null : Number(event.target.value))}
          >
            <option value="">Off</option>
            {Array.from({ length: MAX_TEST_THRESHOLD + 1 }, (_, index) => (
              <option key={index} value={index}>{index}</option>
            ))}
          </select>
          <Icon name="down" size={15} />
        </span>
      </span>
    </label>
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
  onBack: () => void;
  onConfirm: (approval?: string) => void;
}) {
  const { review } = props;
  const preview = review.preview;
  const covered = preview.balanceAfter !== null;
  const unchecked = review.expectation !== undefined;
  const earliestDue = review.now + review.delaySeconds;
  const authorizer = review.before.changePolicyTriplets[review.draft.tripletIndex];
  return (
    <>
      <PolicyComparison
        account={props.account}
        cancelOnly={review.cancelOnly}
        before={review.before}
        after={review.draft.proposedPolicy}
        labelOf={props.labelOf}
      />
      <div className="note warn policy-warning">
        <Icon name="alert" size={17} />
        <div>
          <strong>This cancels all waiting transfers.</strong>
          <p>
            {authorizer && <>Current rule · {describeRule(authorizer)}. </>}
            {review.delaySeconds === 0
              ? "It can take effect in the inclusion block. A watchtower alert can delay activation."
              : `It waits ${formatDuration(review.delaySeconds)} from the block that includes it: due at ${utcTime(earliestDue)} at the earliest. Until then the node refuses this account's transfers.`}
            {review.replaces && " It replaces the change that waits."}
          </p>
        </div>
      </div>
      <details className="policy-cost" open={!covered}>
        <summary>
          Maximum fee
          <span className="num">
            <strong>{formatAmount(preview.maxFee)}</strong>
            <Icon name="down" size={15} />
          </span>
        </summary>
        <dl className="facts">
          <dt>Gas</dt>
          <dd>{formatAmount(String(preview.gas))}</dd>
          <dt>Balance after</dt>
          <dd>{covered ? formatAmount(preview.balanceAfter ?? "0") : "Not enough"}</dd>
        </dl>
      </details>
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
      <SigningActions
        plan={review.plan} signing={props.signing} unchecked={unchecked}
        disabled={(!covered && !unchecked)}
        scheme={props.scheme} onBack={props.onBack} onConfirm={props.onConfirm}
      />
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
