import { type ReactNode, useState } from "react";

import { schemeName } from "@/lib/networkSchemes.mjs";
import { comparePolicies, describeRule, matchingKey, ownersText, ruleDelay, sameSlot } from "@/lib/policyChange";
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
  const { ruleRows, removed, added, keysChanged, guardianChanged, count } = comparePolicies(before, after);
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
            {!full && <PublicKeys keys={before.keys} side="Current" compareWith={after.keys} />}
            <PublicKeys keys={after.keys} side="Proposed" highlight={!full} compareWith={full ? undefined : before.keys} />
            {keysChanged && (
              <p className="small">
                The account address stays the same.{" "}
                {before.keys.some(({ slots }) => matchingKey(after.keys, slots))
                  ? "Unchanged keys stay in place."
                  : `The proposed ${after.keys.length === 1 ? "key takes" : "keys take"} over when the policy activates.`}
              </p>
            )}
          </section>
        )}
        {full && after.transferTriplets.length === 0 && (
          <div className="policy-item"><strong>Transfer rules</strong>None</div>
        )}
        {full && after.changePolicyTriplets.length === 0 && (
          <div className="policy-item"><strong>Policy rules</strong>None</div>
        )}
        {ruleRows.map(
          ({ label, previous, next, changed, movedFrom }) =>
            (full ? next !== undefined : changed) && (
              <div className="policy-item" key={label}>
                <strong>{label}</strong>
                {full ? describeRule(next!) : <RuleChange previous={previous} next={next} movedFrom={movedFrom} />}
              </div>
            )
        )}
        {(full || guardianChanged) && (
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
                <span key={address + index}>
                  {index > 0 && ", "}
                  <ExplorerLink kind="account" value={address}>
                    {labelOf(address) === address ? shortAddress(address) : labelOf(address)}
                  </ExplorerLink>
                </span>
              ))
            : addresses.map((address, index) =>
                removed.includes(address) ? (
                  <span className="minus token" key={address + index}>
                    <ExplorerLink kind="account" value={address}>− {labelOf(address)}</ExplorerLink>
                  </span>
                ) : (
                  <span className="plus token" key={address + index}>
                    <ExplorerLink kind="account" value={address}>+ {labelOf(address)}</ExplorerLink>
                  </span>
                )
              )}
          <Icon name="down" size={15} />
        </span>
      </summary>
      {addresses.map((address, index) => {
        const name = labelOf(address);
        const custom = name === address || name === shortAddress(address);
        const wasRemoved = removed.includes(address);
        return (
          <div className={"policy-address " + (full ? "" : wasRemoved ? "minus" : "plus")} key={address + index}>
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

export function PublicKeys({ keys, side, compareWith, highlight = true, showRetained = false }: {
  keys: PolicyView["keys"];
  side: "Current" | "Proposed";
  highlight?: boolean;
  compareWith?: PolicyView["keys"] | undefined;
  showRetained?: boolean;
}) {
  return keys.map(({ slots }, index) =>
    slots.map(({ publicKey, schemeType }, position) => {
      const other = compareWith && matchingKey(compareWith, slots);
      const retained = other && sameSlot(slots[position], other.slots[position]);
      if (retained && !showRetained) return null;
      const mark = highlight && !retained;
      const scheme = schemeName(schemeType) ?? "Scheme " + schemeType;
      const keyNumber = keys.length > 1 ? " " + (index + 1) : "";
      const slotLabel = slots.length > 1 ? (position === 0 ? " · Primary" : " · Backup") : "";
      return (
        <div
          key={index + "-" + position}
          className={"policy-address " + (!mark ? "" : side === "Current" ? "minus" : "plus")}
        >
          <div className="key-label">
            {mark && <b aria-hidden="true">{side === "Current" ? "−" : "+"}</b>}
            {(mark || keyNumber || slotLabel) && (
              <strong>
                {!mark ? "Key" : side}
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

export function RuleChange({ previous, next, movedFrom }: { previous?: Triplet; next?: Triplet; movedFrom?: number }) {
  if (movedFrom && previous && next) {
    return (
      <span className="policy-values-line">
        <span>Moved from rule {movedFrom} ·</span>
        {describeRule(next)}
      </span>
    );
  }
  if (!previous || !next) {
    return (
      <span className={(next ? "plus" : "minus") + " token"}>
        {next ? "+" : "−"} {describeRule(next ?? previous!)}
      </span>
    );
  }
  // Leave unchanged requirements out of the red and blue highlights.
  const changes = (rule: Triplet) => [
    previous.ownerThreshold !== next.ownerThreshold && ownersText(rule.ownerThreshold),
    previous.guardianRequired !== next.guardianRequired && (rule.guardianRequired ? "Guardian required" : "No guardian required"),
    previous.delay !== next.delay && ruleDelay(rule),
  ].filter(Boolean).join(" · ");
  return <Change previous={changes(previous)} next={changes(next)} />;
}

export function Change({ previous, next }: { previous: ReactNode; next: ReactNode }) {
  return (
    <span className="policy-values-line">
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
