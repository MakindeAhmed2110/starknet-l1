"use client";

/** A fault a form can put in what it sends, with its checks off. */
export interface PickableFault<Id extends string> {
  id: Id;
  /** What the fault is, as the picker names it. */
  label: string;
  /** What it changes. */
  detail: string;
}

/**
 * The faults a form can put in what it sends, with its checks off: one at a time. `unavailable`
 * says why one cannot apply now, or `undefined` when it can.
 */
export function FaultPicker<Id extends string>(props: {
  faults: readonly PickableFault<Id>[];
  fault: Id;
  unavailable: (id: Id) => string | undefined;
  onChange: (fault: Id) => void;
}) {
  return (
    <fieldset className="faults">
      <legend>Break it</legend>
      {props.faults.map((fault) => {
        const unavailable = props.unavailable(fault.id);
        return (
          <label key={fault.id} className={`fault${props.fault === fault.id ? " on" : ""}`}>
            <input
              type="radio"
              name="fault"
              value={fault.id}
              checked={props.fault === fault.id}
              disabled={unavailable !== undefined}
              onChange={() => props.onChange(fault.id)}
            />
            <span>
              <span className="fault-name">{fault.label}</span>
              <span className="hint small">{unavailable ?? fault.detail}</span>
            </span>
          </label>
        );
      })}
    </fieldset>
  );
}
