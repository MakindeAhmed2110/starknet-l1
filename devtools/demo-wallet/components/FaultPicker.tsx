"use client";

import { FAULTS, type FaultContext, type FaultId, faultUnavailable } from "@/lib/faults";

/** The faults the Send form can put in a transfer, with its checks off: one at a time. */
export function FaultPicker(props: { fault: FaultId; context: FaultContext; onChange: (fault: FaultId) => void }) {
  return (
    <fieldset className="faults">
      <legend>Break it</legend>
      {FAULTS.map((fault) => {
        const unavailable = faultUnavailable(fault.id, props.context);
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
