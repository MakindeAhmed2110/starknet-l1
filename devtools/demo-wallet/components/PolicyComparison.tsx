import { type ReactNode, useState } from "react";

import { schemeName } from "@/lib/networkSchemes.mjs";
import { comparePolicies, describeRule, ownersText, ruleDelay, ruleSigners } from "@/lib/policyChange";
import { ExplorerLink } from "./ExplorerLink";
import { shortAddress } from "@/lib/recipient";
import type { PolicyView, Triplet } from "@/lib/signer/protocol";

import { CopyFull } from "./Copy";
import { Icon } from "./Icons";

type LabelOf = (address: string) => string;

interface ComparisonProps {
  account: string;
  cancelOnly: boolean;
  before: PolicyView;
  after: PolicyView;
  labelOf: LabelOf;
  guardianReview?: boolean;
}

/** Both views use the snapshot priced at Review, even if the account changes before Confirm. */
export function PolicyComparison({ account, cancelOnly, before, after, labelOf, guardianReview }: ComparisonProps) {
  const [full, setFull] = useState(false);
  const { ruleRows, removed, added, keysChanged, count } = comparePolicies(before, after);
  const multipleKeys = after.keys.length > 1 || (!full && before.keys.length > 1);
  return (
    <div className="policy-review">
      <header className="around">
        <div className="title-line">
          <span className="policy-mark">
            <Icon name="shield" size={22} />
          </span>
          <div>
            <h2 id="policy-title">{cancelOnly && !count ? "Review cancellation" : "Review changes"}</h2>
            <div className="byline">{account}{!guardianReview && " · Step 2 of 2"}</div>
          </div>
        </div>
        <div className="seg" role="group" aria-label="Review view">
          <button aria-pressed={!full} onClick={() => setFull(false)}>
            Changes <span>{count}</span>
          </button>
          <button aria-pressed={full} onClick={() => setFull(true)}>
            Full policy
          </button>
        </div>
      </header>
      <div className="policy-values" aria-live="polite">
        {!full && !count && <p>{guardianReview ? "The policy stays the same." : "Your policy stays the same."}</p>}
        {(keysChanged || full) && (
          <section className="key-group">
            <h3>
              <Icon name="key" size={17} />
              {full ? "Proposed signing" : "Signing"} {multipleKeys ? "keys" : "key"}
            </h3>
            {!full && <PublicKeys keys={before.keys} side="Current" />}
            <PublicKeys keys={after.keys} side="Proposed" highlight={!full} />
            {keysChanged && (
              <p className="small">
                The account address stays the same. The proposed {after.keys.length === 1 ? "key takes" : "keys take"} over
                when the policy activates.
              </p>
            )}
          </section>
        )}
        {ruleRows.map(
          ({ label, previous, next, changed }) =>
            (full ? next !== undefined : changed) && (
              <div className="policy-item" key={label}>
                <strong>{label}</strong>
                {full ? describeRule(next!) : <RuleChange previous={previous} next={next} />}
              </div>
            )
        )}
        {(full || before.guardian !== after.guardian) && (
          <div className="policy-item">
            <strong>Guardian</strong>
            {full ? (
              after.guardian ? (
                <ExplorerLink kind="account" value={after.guardian}>{labelOf(after.guardian)}</ExplorerLink>
              ) : (
                "None"
              )
            ) : (
              <Change
                previous={before.guardian ? <ExplorerLink kind="account" value={before.guardian}>{labelOf(before.guardian)}</ExplorerLink> : "None"}
                next={after.guardian ? <ExplorerLink kind="account" value={after.guardian}>{labelOf(after.guardian)}</ExplorerLink> : "None"}
              />
            )}
            {(after.guardian || (!full && before.guardian)) && (
              <details className="address-toggle">
                <summary>Full guardian address <Icon name="down" size={14} /></summary>
                {!full && before.guardian && <div>Previous <CopyFull explore="account" value={before.guardian} what="previous guardian address" /></div>}
                {after.guardian && <div>Proposed <CopyFull explore="account" value={after.guardian} what="proposed guardian address" /></div>}
              </details>
            )}
          </div>
        )}
        {(["thresholdAsGuardian", "thresholdAsWatcher"] as const).map(
          (field) =>
            (full || before[field] !== after[field]) && (
              <div className="policy-item" key={field}>
                <strong>{field === "thresholdAsGuardian" ? "Guardian signing" : "Send alerts"}</strong>
                {full ? (
                  ownersText(after[field])
                ) : (
                  <Change previous={ownersText(before[field])} next={ownersText(after[field])} />
                )}
              </div>
            )
        )}
        <ReviewWatchtowers
          full={full}
          addresses={full ? after.watchers : [...removed, ...added]}
          removed={removed}
          labelOf={labelOf}
        />
      </div>
    </div>
  );
}

function ReviewWatchtowers({
  full,
  addresses,
  removed,
  labelOf,
}: {
  full: boolean;
  addresses: string[];
  removed: string[];
  labelOf: LabelOf;
}) {
  if (!addresses.length) {
    return full ? (
      <div className="policy-item">
        <strong>Watchtowers</strong>None
      </div>
    ) : null;
  }
  return (
    <details className="review-watch">
      <summary className="policy-item">
        <strong>Watchtowers</strong>
        <span className="policy-values-line">
          {full
            ? addresses.map((address, index) => (
                <span key={address}>
                  {index > 0 && ", "}
                  <ExplorerLink kind="account" value={address}>
                    {labelOf(address) === address ? shortAddress(address) : labelOf(address)}
                  </ExplorerLink>
                </span>
              ))
            : addresses.map((address) =>
                removed.includes(address) ? (
                  <span className="minus token" key={address}>
                    <ExplorerLink kind="account" value={address}>− {labelOf(address)}</ExplorerLink>
                  </span>
                ) : (
                  <span className="plus token" key={address}>
                    <ExplorerLink kind="account" value={address}>+ {labelOf(address)}</ExplorerLink>
                  </span>
                )
              )}
          <Icon name="down" size={15} />
        </span>
      </summary>
      {addresses.map((address) => {
        const name = labelOf(address);
        const custom = name === address || name === shortAddress(address);
        const wasRemoved = removed.includes(address);
        return (
          <div className={"policy-address " + (full ? "" : wasRemoved ? "minus" : "plus")} key={address}>
            <strong>
              {!full && (wasRemoved ? "− Removed · " : "+ Added · ")}
              {custom ? "Custom address" : name}
            </strong>
            <CopyFull explore="account" value={address} what={"watchtower address " + name} />
          </div>
        );
      })}
    </details>
  );
}

export function PublicKeys({ keys, side, highlight = true }: {
  keys: PolicyView["keys"];
  side: "Current" | "Proposed";
  highlight?: boolean;
}) {
  return keys.map(({ slots }, index) =>
    slots.map(({ publicKey, schemeType }, position) => {
      const scheme = schemeName(schemeType) ?? "Scheme " + schemeType;
      const keyNumber = keys.length > 1 ? " " + (index + 1) : "";
      const slotLabel = slots.length > 1 ? " · Slot " + (position + 1) : "";
      return (
        <div
          key={index + "-" + position}
          className={"policy-address " + (!highlight ? "" : side === "Current" ? "minus" : "plus")}
        >
          <div className="key-label">
            {highlight && <b aria-hidden="true">{side === "Current" ? "−" : "+"}</b>}
            {(highlight || keyNumber || slotLabel) && (
              <strong>
                {!highlight ? "Key" : side}
                {keyNumber}
                {slotLabel} ·{" "}
              </strong>
            )}
            {scheme}
          </div>
          <CopyFull value={publicKey} what={side.toLowerCase() + " public key" + keyNumber + slotLabel} />
        </div>
      );
    })
  );
}

export function RuleChange({ previous, next }: { previous?: Triplet; next?: Triplet }) {
  if (!previous || !next) {
    return (
      <span className={(next ? "plus" : "minus") + " token"}>
        {next ? "+" : "−"} {describeRule(next ?? previous!)}
      </span>
    );
  }
  if (ruleSigners(previous) === ruleSigners(next)) {
    return <Change context={ruleSigners(previous)} previous={ruleDelay(previous)} next={ruleDelay(next)} />;
  }
  if (previous.delay === next.delay) {
    return <Change context={ruleDelay(previous)} previous={ruleSigners(previous)} next={ruleSigners(next)} />;
  }
  return <Change previous={describeRule(previous)} next={describeRule(next)} />;
}

export function Change({ previous, next, context }: { previous: ReactNode; next: ReactNode; context?: string }) {
  return (
    <span className="policy-values-line">
      {context && <span>{context} ·</span>}
      <span className="minus token">
        <span className="visually-hidden">Current </span>
        {previous}
      </span>
      <Icon name="arrow" size={16} />
      <span className="plus token">
        <span className="visually-hidden">Proposed </span>
        {next}
      </span>
    </span>
  );
}
