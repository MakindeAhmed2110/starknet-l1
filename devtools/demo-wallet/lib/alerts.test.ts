import { describe, expect, it } from "vitest";

import {
  ALERT_FAULTS,
  type AlertContext,
  activeAlert,
  alertFaultUnavailable,
  applyAlertFault,
  brokenAlertRule,
  expectAlertAnswer,
  expiryOf,
  isWatchtower,
  levelText,
  longestActiveStep,
} from "./alerts";
import type { AccountAlert, DelayParams } from "./nodeApi";

const TOWER = "0x" + "0b".repeat(32);
const OTHER = "0x" + "0c".repeat(32);
const PARAMS: DelayParams = {
  maxOwnerDelaySecs: 172_800,
  maxRecoveryDelaySecs: 604_800,
  timeGridSecs: 60,
  alertDelaysSecs: [300, 600, 1_200],
  watchtowers: [TOWER],
  maxConfigChangeTip: "10",
  maxAlertTip: "10",
};
// Level 2, raised at 1,000: 1,000 + 600 on the grid of 60 is 1,620.
const RAISED: AccountAlert = { level: 2, raisedAt: 1_000, expiresAt: 1_620 };

function context(overrides: Partial<AlertContext> = {}): AlertContext {
  return { address: TOWER, alert: undefined, now: 1_050, params: PARAMS, ...overrides };
}

describe("alert rules", () => {
  it("takes alerts from the network's watchtowers alone, whatever the case of the address", () => {
    expect(isWatchtower(TOWER.toUpperCase().replace("0X", "0x"), PARAMS)).toBe(true);
    expect(isWatchtower(OTHER, PARAMS)).toBe(false);
    expect(brokenAlertRule(1, "1", context({ address: OTHER }))?.refusal).toBe("WATCHTOWER_NOT_ON_WHITELIST");
  });

  it("is active before its expiry and not at it", () => {
    expect(activeAlert(RAISED, 1_619)).toBe(RAISED);
    expect(activeAlert(RAISED, 1_620)).toBeUndefined();
    expect(activeAlert(undefined, 0)).toBeUndefined();
  });

  it("expires its step after it was first raised, on the grid, and keeps that time when it rises", () => {
    expect(expiryOf(1, 1_050, undefined, PARAMS)).toBe(1_380);
    // Raised to 3 while 2 is active: from 1,000, not from now.
    expect(expiryOf(3, 1_500, RAISED, PARAMS)).toBe(2_220);
    expect(expiryOf(0, 1_050, undefined, PARAMS)).toBeUndefined();
    expect(expiryOf(4, 1_050, undefined, PARAMS)).toBeUndefined();
  });

  it("refuses a level with no step, then one not above the active alert, then a priority above the cap", () => {
    expect(brokenAlertRule(0, "1", context())?.refusal).toBe("ALERT_LEVEL_NAMES_NO_STEP");
    expect(brokenAlertRule(4, "1", context())?.refusal).toBe("ALERT_LEVEL_NAMES_NO_STEP");
    expect(brokenAlertRule(2, "1", context({ alert: RAISED }))?.refusal).toBe("ALERT_NOT_ABOVE_ACTIVE");
    expect(brokenAlertRule(1, "1", context({ alert: RAISED }))?.refusal).toBe("ALERT_NOT_ABOVE_ACTIVE");
    expect(brokenAlertRule(3, "1", context({ alert: RAISED }))).toBeUndefined();
    // Once the alert expired, any level goes.
    expect(brokenAlertRule(1, "1", context({ alert: RAISED, now: 1_620 }))).toBeUndefined();
    expect(brokenAlertRule(1, "11", context())?.refusal).toBe("PRIORITY_ABOVE_CAP");
    expect(brokenAlertRule(1, "10", context())).toBeUndefined();
    // The node's order: the level before the cap.
    expect(brokenAlertRule(0, "11", context())?.refusal).toBe("ALERT_LEVEL_NAMES_NO_STEP");
  });

  it("makes a follower's transfers wait the longest step among the active alerts", () => {
    const level1: AccountAlert = { level: 1, raisedAt: 1_000, expiresAt: 1_320 };
    expect(longestActiveStep([level1, RAISED, undefined], 1_050, PARAMS)).toBe(600);
    expect(longestActiveStep([level1, RAISED], 1_620, PARAMS)).toBeUndefined();
    expect(longestActiveStep([level1, { level: 1, raisedAt: 1_300, expiresAt: 1_620 }], 1_400, PARAMS)).toBe(300);
    expect(longestActiveStep([], 1_050, PARAMS)).toBeUndefined();
  });

  it("names a level with its step", () => {
    expect(levelText(3, PARAMS)).toBe("Level 3: 20 min");
    expect(levelText(0, PARAMS)).toBe("Level 0");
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
    expect(applyAlertFault("levelNoStep", draft, 4, undefined, PARAMS)).toEqual({ ...draft, level: 0 });
    expect(applyAlertFault("notAboveActive", draft, 4, RAISED, PARAMS)).toEqual({ ...draft, level: 2 });
    expect(applyAlertFault("priorityAboveCap", draft, 4, undefined, PARAMS)).toEqual({ ...draft, priority: "11" });
    expect(applyAlertFault("badSignature", draft, 4, undefined, PARAMS)).toBe(draft);
  });

  it("says when a fault cannot apply", () => {
    expect(alertFaultUnavailable("spentNonce", 0, undefined)).toMatch(/sent nothing yet/);
    expect(alertFaultUnavailable("spentNonce", 1, undefined)).toBeUndefined();
    expect(alertFaultUnavailable("notAboveActive", 4, undefined)).toMatch(/Needs an active alert/);
    expect(alertFaultUnavailable("notAboveActive", 4, RAISED)).toBeUndefined();
  });

  it("expects the node's refusal for each fault, in the node's order", () => {
    const expect_ = (id: Parameters<typeof applyAlertFault>[0], alert?: AccountAlert, covered = true, poolTx = false) =>
      expectAlertAnswer(id, applyAlertFault(id, draft, 4, alert, PARAMS), 4, context({ alert }), covered, poolTx);
    expect(expect_("truncated").refusals).toEqual(["MALFORMED_TRANSACTION"]);
    expect(expect_("badSignature").refusals).toEqual(["INVALID_SIGNATURE"]);
    expect(expect_("spentNonce").refusals).toEqual(["NONCE_EXPIRED"]);
    expect(expect_("nonceAhead").refusals).toEqual(["NONCE_AHEAD"]);
    expect(expect_("levelNoStep").refusals).toEqual(["ALERT_LEVEL_NAMES_NO_STEP"]);
    expect(expect_("notAboveActive", RAISED).refusals).toEqual(["ALERT_NOT_ABOVE_ACTIVE"]);
    expect(expect_("priorityAboveCap").refusals).toEqual(["PRIORITY_ABOVE_CAP"]);
    expect(expect_("none", undefined, false).refusals).toEqual(["BALANCE_NOT_COVERED"]);
    expect(expect_("none")).toEqual({ accepts: true, refusals: [], text: "Accepted." });
    expect(expect_("none", undefined, true, true)).toMatchObject({ accepts: true, refusals: ["MARGIN_NOT_MET"] });
    // A priority of 0 raises nothing over the pool transaction it would replace.
    const free = { ...draft, priority: "0" };
    expect(expectAlertAnswer("none", free, 4, context({}), true, true)).toMatchObject({ accepts: false, refusals: ["MARGIN_NOT_MET"] });
  });
});
