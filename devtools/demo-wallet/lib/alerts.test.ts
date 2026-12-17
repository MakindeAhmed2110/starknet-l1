import { describe, expect, it } from "vitest";

import {
  ALERT_FAULTS, type AlertContext, alertFaultUnavailable, applyAlertFault, brokenAlertRule, expectAlertAnswer,
  levelText, longestActiveStep, loweringAllowedAt,
} from "./alerts";
import type { AccountAlert, DelayParams } from "./nodeApi";

const PARAMS: DelayParams = { maxConfigChangeTip: "10", maxAlertTip: "10" };
const RAISED: AccountAlert = { level: 3, levelSetAt: 1_000 };

function context(overrides: Partial<AlertContext> = {}): AlertContext {
  return { threshold: 1, alert: undefined, now: 1_050, params: PARAMS, ...overrides };
}

describe("alert rules", () => {
  it("requires explicit authority and enough keys", () => {
    expect(brokenAlertRule(3, "1", context({ threshold: null }))?.refusal).toBe("ROLE_DISABLED");
    expect(brokenAlertRule(3, "1", context({ threshold: 2 }))?.refusal).toBe("SIGNATURE_COUNT_MISMATCH");
  });

  it("can clear at the exact lower bound", () => {
    expect(loweringAllowedAt(RAISED)).toBe(8200);
    expect(brokenAlertRule(0, "1", context({ alert: RAISED, now: 8199 }))?.refusal).toBe("ALERT_LOWERING_TOO_EARLY");
    expect(brokenAlertRule(0, "1", context({ alert: RAISED, now: 8200 }))).toBeUndefined();
  });

  it("can raise before the bound and cannot repeat after it", () => {
    expect(brokenAlertRule(4, "1", context({ alert: RAISED }))).toBeUndefined();
    expect(brokenAlertRule(3, "1", context({ alert: RAISED, now: 12345 }))?.refusal).toBe("ALERT_LEVEL_UNCHANGED");
  });

  it("checks supported levels and the priority cap", () => {
    expect(brokenAlertRule(2, "1", context())?.refusal).toBe("INVALID_ALERT_LEVEL");
    expect(brokenAlertRule(3, "11", context())?.refusal).toBe("PRIORITY_ABOVE_CAP");
  });

  it("uses the longest active duration", () => {
    expect(longestActiveStep([RAISED, { level: 4, levelSetAt: 0 }])).toBe(21600);
    expect(longestActiveStep([undefined])).toBeUndefined();
  });

  it("distinguishes clearing from setting a duration", () => {
    expect(levelText(0)).toBe("Clear alert");
    expect(levelText(3)).toContain("2 h");
  });
});

describe("alert faults", () => {
  const draft = { nonce: 4, priority: "1", level: 3 };

  it("lists each fault once", () => {
    expect(new Set(ALERT_FAULTS.map((fault) => fault.id)).size).toBe(ALERT_FAULTS.length);
  });

  it("puts each fault in the draft", () => {
    expect(applyAlertFault("spentNonce", draft, 4, undefined, PARAMS)).toEqual({ ...draft, nonce: 3 });
    expect(applyAlertFault("nonceAhead", draft, 4, undefined, PARAMS)).toEqual({ ...draft, nonce: 5 });
    expect(applyAlertFault("clear", draft, 4, undefined, PARAMS)).toEqual({ ...draft, level: 0 });
    expect(applyAlertFault("repeatLevel", draft, 4, RAISED, PARAMS)).toEqual({ ...draft, level: 3 });
    expect(applyAlertFault("priorityAboveCap", draft, 4, undefined, PARAMS)).toEqual({ ...draft, priority: "11" });
    expect(applyAlertFault("badSignature", draft, 4, undefined, PARAMS)).toBe(draft);
  });

  it("says when a fault cannot apply", () => {
    expect(alertFaultUnavailable("spentNonce", 0, undefined)).toMatch(/sent nothing yet/);
    expect(alertFaultUnavailable("spentNonce", 1, undefined)).toBeUndefined();
    expect(alertFaultUnavailable("repeatLevel", 4, undefined)).toMatch(/Needs an active alert/);
    expect(alertFaultUnavailable("repeatLevel", 4, RAISED)).toBeUndefined();
  });

  it("expects the node's refusal for each fault, in the node's order", () => {
    const expect_ = (id: Parameters<typeof applyAlertFault>[0], alert?: AccountAlert, covered = true, pending = false) =>
      expectAlertAnswer(id, applyAlertFault(id, draft, 4, alert, PARAMS), 4, context({ alert }), covered, pending);
    expect(expect_("truncated").refusals).toEqual(["MALFORMED_TRANSACTION"]);
    expect(expect_("badSignature").refusals).toEqual(["INVALID_SIGNATURE"]);
    expect(expect_("spentNonce").refusals).toEqual(["NONCE_TOO_LOW"]);
    expect(expect_("nonceAhead").refusals).toEqual(["NONCE_TOO_HIGH"]);
    expect(expect_("clear").refusals).toEqual(["ALERT_LEVEL_UNCHANGED"]);
    expect(expect_("repeatLevel", RAISED).refusals).toEqual(["ALERT_LEVEL_UNCHANGED"]);
    expect(expect_("priorityAboveCap").refusals).toEqual(["PRIORITY_ABOVE_CAP"]);
    expect(expect_("none", undefined, false).refusals).toEqual(["INSUFFICIENT_FUNDS"]);
    expect(expect_("none")).toEqual({ accepts: true, refusals: [], text: "Accepted." });
    expect(expect_("none", undefined, true, true)).toMatchObject({ accepts: true, refusals: ["REPLACEMENT_UNDERPRICED"] });
    // The earlier submission might already have left the pool.
    const free = { ...draft, priority: "0" };
    expect(expectAlertAnswer("none", free, 4, context({}), true, true)).toMatchObject({ accepts: true, refusals: ["REPLACEMENT_UNDERPRICED"] });
  });
});
