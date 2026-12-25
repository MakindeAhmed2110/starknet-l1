import type { Dispatch, SetStateAction } from "react";
import { ExplorerLink } from "./ExplorerLink";
import { Icon } from "./Icons";
import { MAX_TRIPLETS } from "@/lib/nodeApi";
import { DELAY_SECONDS } from "@/lib/duration";
import { delayText, describeRule, MAX_TEST_THRESHOLD, ownersText, sameRule, type PolicyForm } from "@/lib/policyChange";
import type { Triplet } from "@/lib/signer/protocol";

const delay = (tag: number) => (tag === 0 ? "Immediate" : delayText(tag));
const signature = (item: Triplet) =>
  item.ownerThreshold === 0 && item.guardianRequired
    ? "Guardian alone"
    : ownersText(item.ownerThreshold) + (item.guardianRequired ? " + guardian" : "");
const labels = { transferTriplets: "Transfers", changePolicyTriplets: "Policy changes" };
export type RuleKind = keyof typeof labels;
export type RuleEdit = { index: number; item: Triplet };

export function RuleList({
  checksOff,
  ownerCount,
  guardian,
  groups,
  kind,
  setKind,
  editing,
  setEditing,
  onChange,
}: {
  checksOff: boolean;
  ownerCount: number;
  guardian: string | null;
  groups: PolicyForm;
  kind: RuleKind;
  setKind: (kind: RuleKind) => void;
  editing?: RuleEdit;
  setEditing: Dispatch<SetStateAction<RuleEdit | undefined>>;
  onChange: (groups: PolicyForm) => void;
}) {
  const list = groups[kind];
  const adding = editing?.index === list.length;
  const maxOwners = checksOff ? MAX_TEST_THRESHOLD : ownerCount;
  const times = DELAY_SECONDS.slice(0, !checksOff && kind === "transferTriplets" ? 9 : undefined)
    .map((_, index) => delay(index));
  const duplicate =
    !checksOff && editing && list.some((item, index) => index !== editing.index && sameRule(item, editing.item));
  function commit(next: Triplet[]) {
    onChange({ ...groups, [kind]: next });
    setEditing(undefined);
  }
  function field(
    label: string,
    options: string[],
    value: number,
    change: (value: number) => Partial<Triplet>,
    disabledIndex = -1,
  ) {
    const id = "rule-" + label.toLowerCase().replaceAll(" ", "-");
    return (
      <div className="field">
        <label htmlFor={id}>{label}</label>
        <div className="select-wrap">
          <select
            id={id}
            value={value}
            onChange={(event) =>
              setEditing({ ...editing!, item: { ...editing!.item, ...change(Number(event.target.value)) } })
            }
          >
            {options.map((name, index) => (
              <option key={name} disabled={!checksOff && index === disabledIndex} value={index}>
                {name}
              </option>
            ))}
          </select>
          <Icon name="down" size={15} />
        </div>
      </div>
    );
  }
  return (
    <section className="rule-editor">
      <div className="rules-title">
        <h3>Authorization rules</h3>
        <span className="hint">
          {ownerCount} owner {ownerCount === 1 ? "key" : "keys"} ·{" "}
          {groups.guardian === null ? "No guardian" : (
            <ExplorerLink kind="account" value={groups.guardian}>Guardian {guardian}</ExplorerLink>
          )}
        </span>
      </div>
      <div className="seg" role="group" aria-label="Action">
        {(["transferTriplets", "changePolicyTriplets"] as const).map((group) => (
          <button key={group} disabled={!!editing} aria-pressed={kind === group} onClick={() => setKind(group)}>
            {labels[group]}
            <span>{groups[group].length}</span>
          </button>
        ))}
      </div>
      {editing ? (
        <div className="rule-edit">
          <h3>
            {adding ? "Add" : "Edit"} {kind === "transferTriplets" ? "transfer" : "policy change"} rule
          </h3>
          <div className="triplet">
            {field(
              "Owner signatures",
              Array.from({ length: maxOwners + 1 }, (_, i) => String(i)),
              editing.item.ownerThreshold,
              (n) => (n === 0 && !checksOff ? { ownerThreshold: 0, guardianRequired: true } : { ownerThreshold: n }),
              guardian === null ? 0 : -1,
            )}
            {field(
              "Guardian",
              ["Not required", "Required"],
              Number(editing.item.guardianRequired),
              (n) => ({ guardianRequired: !!n }),
              editing.item.ownerThreshold === 0 ? 0 : guardian === null ? 1 : -1,
            )}
            {field("Delay", times, editing.item.delay, (delay) => ({ delay }))}
          </div>
          {duplicate ? (
            <p role="alert" className="error">
              This rule already exists. Change the signers or the delay.
            </p>
          ) : (
            <p className="hint" aria-live="polite">
              {checksOff && "Checks off · "}
              {signature(editing.item)} · {delay(editing.item.delay)}
            </p>
          )}
          <div className="around">
            {!adding && (checksOff || list.length > 1) && (
              <button className="btn link" onClick={() => commit(list.filter((_, index) => index !== editing.index))}>
                Remove
              </button>
            )}
            <span className="spacer" />
            <button className="btn" onClick={() => setEditing(undefined)}>
              Cancel
            </button>
            <button
              className="btn primary"
              disabled={duplicate}
              onClick={() => {
                const next = [...list];
                next[editing.index] = editing.item;
                commit(next);
              }}
            >
              {adding ? "Add rule" : "Save rule"}
            </button>
          </div>
        </div>
      ) : (
        <>
          <p className="hint rules-hint">
            Each rule is a separate way to authorize {kind === "transferTriplets" ? "a transfer" : "a policy change"}.
          </p>
          {list.map((item, index) => (
            <button
              key={index}
              className="rule-line"
              aria-label={"Edit " + labels[kind] + " rule " + (index + 1) + ", " + describeRule(item)}
              onClick={() => setEditing({ index, item })}
            >
              <span className="rule-icon">
                <Icon name={item.guardianRequired ? "shield" : "key"} size={16} />
              </span>
              {signature(item)}
              <span className="num">{delay(item.delay)}</span>
              <Icon name="right" size={16} />
            </button>
          ))}
          <div className="around rule-bottom">
            <button
              className="btn link"
              disabled={list.length >= MAX_TRIPLETS + Number(checksOff)}
              onClick={() => {
                const next = times
                  .map((_, index) => ({
                    guardianRequired: false,
                    delay: (index + 1) % times.length,
                    ownerThreshold: 1,
                  }))
                  .find((candidate) => !list.some((item) => sameRule(candidate, item)))!;
                setEditing({ index: list.length, item: next });
              }}
            >
              <Icon name="plus" size={16} />
              Add rule
            </button>
            <span className="hint num" aria-live="polite">
              {list.length} of {MAX_TRIPLETS} rules
            </span>
          </div>
        </>
      )}
    </section>
  );
}
