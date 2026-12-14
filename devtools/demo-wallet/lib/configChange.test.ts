import { describe, expect, it } from "vitest";

import {
  type ChangeContext,
  type ChangeDraft,
  NO_CHANGE,
  UNLISTED_WATCHTOWER,
  applyChange,
  applyChangeFault,
  brokenChangeRule,
  changeDelaySeconds,
  changeFaultUnavailable,
  changeFrom,
  describeChange,
  dueTime,
  expectChangeAnswer,
  formOf,
  isTrivial,
} from "./configChange";
import { type DelayParams, MAX_WATCHTOWERS, type PendingChange, type TransferDelays } from "./nodeApi";
import type { DefinitionView } from "./signer/protocol";

const ME = `0x${"0e".repeat(32)}`;
const GUARDIAN = `0x${"00".repeat(32)}`;
const TOWER_A = `0x${"0a".repeat(32)}`;
const TOWER_B = `0x${"0b".repeat(32)}`;

const DEFINITION: DefinitionView = {
  keyHashes: [`0x${"11".repeat(32)}`],
  threshold: 1,
  transferDelaySeconds: 180,
  ownerDelaySeconds: 180,
  recoveryDelaySeconds: null,
  watchtowers: [],
  guardian: GUARDIAN,
};
const DELAYS: TransferDelays = { minSecs: 120, maxSecs: 172_800 };
const PARAMS: DelayParams = {
  maxOwnerDelaySecs: 172_800,
  maxRecoveryDelaySecs: 604_800,
  timeGridSecs: 60,
  alertDelaysSecs: [600, 3_600],
  watchtowers: [TOWER_A, TOWER_B],
  maxConfigChangeTip: "10",
  maxAlertTip: "10",
};
const PENDING: PendingChange = {
  change: NO_CHANGE,
  signerSet: "both",
  requestedAt: 1_000,
  ownDueTime: 1_200,
  heldUntil: undefined,
  due: false,
};

function context(overrides: Partial<ChangeContext & { hasGuardian: boolean }> = {}): ChangeContext & { nonce: number; hasGuardian: boolean } {
  return {
    address: ME,
    definition: DEFINITION,
    pendingNotDue: undefined,
    now: 1_050,
    transferDelays: DELAYS,
    params: PARAMS,
    nonce: 4,
    hasGuardian: true,
    ...overrides,
  };
}

const draft = (overrides: Partial<ChangeDraft> = {}): ChangeDraft => ({
  nonce: 4,
  priority: "1",
  signerSet: "both",
  change: NO_CHANGE,
  ...overrides,
});

describe("the change a form makes", () => {
  it("sets only the fields that differ, and watchtowers in increasing order whatever the form's order", () => {
    expect(isTrivial(changeFrom(DEFINITION, formOf(DEFINITION)))).toBe(true);
    expect(changeFrom(DEFINITION, { transferDelaySeconds: 300, ownerDelaySeconds: 180, watchtowers: [TOWER_B, TOWER_A] })).toEqual({
      ...NO_CHANGE,
      transferDelaySeconds: 300,
      watchtowers: [TOWER_A, TOWER_B],
    });
    const following = { ...DEFINITION, watchtowers: [TOWER_A, TOWER_B] };
    expect(isTrivial(changeFrom(following, { ...formOf(following), watchtowers: [TOWER_B, TOWER_A] }))).toBe(true);
    expect(changeFrom(following, { ...formOf(following), watchtowers: [] })).toEqual({ ...NO_CHANGE, watchtowers: [] });
  });

  it("applies to a definition: never turns recovery off, clear removes the guardian", () => {
    expect(applyChange(DEFINITION, NO_CHANGE)).toEqual(DEFINITION);
    expect(
      applyChange({ ...DEFINITION, recoveryDelaySeconds: 600 }, { ...NO_CHANGE, recoveryDelay: "never", guardian: "clear" }),
    ).toEqual({ ...DEFINITION, recoveryDelaySeconds: null, guardian: null });
    expect(applyChange(DEFINITION, { ...NO_CHANGE, recoveryDelay: { after: 900 }, guardian: { set: TOWER_A } })).toEqual({
      ...DEFINITION,
      recoveryDelaySeconds: 900,
      guardian: TOWER_A,
    });
  });

  it("describes each field it sets, and the trivial change as the cancel it is", () => {
    const label = (address: string) => (address === TOWER_A ? "Account 504" : "someone");
    expect(describeChange(NO_CHANGE, label)).toEqual(["Cancels the account's delayed transfers, and changes nothing else"]);
    expect(
      describeChange({ ...NO_CHANGE, transferDelaySeconds: 0, ownerDelaySeconds: 7_200, watchtowers: [TOWER_A] }, label),
    ).toEqual(["Transfer delay: none", "Owner delay: 2 h", "Watchtowers: Account 504"]);
    expect(describeChange({ ...NO_CHANGE, watchtowers: [], recoveryDelay: "never", guardian: "clear" }, label)).toEqual([
      "Recovery: off",
      "Watchtowers: none",
      "Guardian: none",
    ]);
  });
});

describe("when a change is due", () => {
  it("waits the delay of its signer set", () => {
    const definition = { ...DEFINITION, transferDelaySeconds: 300, ownerDelaySeconds: 600, recoveryDelaySeconds: 900 };
    expect(changeDelaySeconds(definition, "both")).toBe(300);
    expect(changeDelaySeconds(definition, "owner")).toBe(600);
    expect(changeDelaySeconds(definition, "guardian")).toBe(900);
    expect(changeDelaySeconds(DEFINITION, "guardian")).toBeUndefined();
  });

  it("rounds a delayed time up to the grid, and leaves no delay at the request's own time", () => {
    expect(dueTime(1_001, 0, 60)).toBe(1_001);
    expect(dueTime(1_001, 180, 60)).toBe(1_200);
    expect(dueTime(1_020, 180, 60)).toBe(1_200);
    expect(dueTime(1_021, 180, 60)).toBe(1_260);
  });
});

describe("the rules of a change, in the node's order", () => {
  it("keeps a change within the bounds that names listed watchtowers", () => {
    expect(brokenChangeRule({ ...NO_CHANGE, watchtowers: [TOWER_A] }, "both", "10", context())).toBeUndefined();
  });

  it("names at most MAX_WATCHTOWERS watchtowers, a bound of the definition the network's come after", () => {
    const towers = (count: number) => Array.from({ length: count }, (_, index) => "0x" + (index + 1).toString(16).padStart(64, "0"));
    const listing = context({ params: { ...PARAMS, watchtowers: towers(MAX_WATCHTOWERS + 1) } });
    expect(brokenChangeRule({ ...NO_CHANGE, watchtowers: towers(MAX_WATCHTOWERS) }, "both", "1", listing)).toBeUndefined();
    expect(brokenChangeRule({ ...NO_CHANGE, watchtowers: towers(MAX_WATCHTOWERS + 1) }, "both", "1", listing)).toEqual({
      refusal: "RULE_NOT_MET",
      text: "A config follows at most 8 watchtowers; this one names 9.",
    });
    // Before the network's bound on the transfer delay.
    expect(
      brokenChangeRule({ ...NO_CHANGE, watchtowers: towers(MAX_WATCHTOWERS + 1), transferDelaySeconds: 119 }, "both", "1", listing)
        ?.text,
    ).toBe("A config follows at most 8 watchtowers; this one names 9.");
  });

  it("bounds the delays, the shortest only for an account with a guardian", () => {
    expect(brokenChangeRule({ ...NO_CHANGE, transferDelaySeconds: 119 }, "both", "1", context())?.refusal).toBe(
      "RULE_NOT_MET",
    );
    const alone = context({ definition: { ...DEFINITION, guardian: null }, hasGuardian: false });
    expect(brokenChangeRule({ ...NO_CHANGE, transferDelaySeconds: 0 }, "owner", "1", alone)).toBeUndefined();
    // Removing the guardian lifts the shortest delay in the same change.
    expect(brokenChangeRule({ ...NO_CHANGE, transferDelaySeconds: 0, guardian: "clear" }, "both", "1", context())).toBeUndefined();
    expect(
      brokenChangeRule({ ...NO_CHANGE, transferDelaySeconds: 172_801, ownerDelaySeconds: 172_801 }, "both", "1", context())
        ?.text,
    ).toBe("The network's longest transfer delay is 2 days.");
    expect(brokenChangeRule({ ...NO_CHANGE, ownerDelaySeconds: 172_801 }, "both", "1", context())?.refusal).toBe(
      "RULE_NOT_MET",
    );
    expect(brokenChangeRule({ ...NO_CHANGE, recoveryDelay: { after: 604_801 } }, "both", "1", context())?.refusal).toBe(
      "RULE_NOT_MET",
    );
  });

  it("keeps the definition's order of delays, before the network's bounds: transfer, then owner, then recovery", () => {
    expect(brokenChangeRule({ ...NO_CHANGE, transferDelaySeconds: 181 }, "both", "1", context())?.text).toBe(
      "The transfer delay, 181 s, may not exceed the owner delay, 180 s.",
    );
    const recovering = context({ definition: { ...DEFINITION, recoveryDelaySeconds: 600 } });
    expect(brokenChangeRule({ ...NO_CHANGE, ownerDelaySeconds: 601 }, "both", "1", recovering)?.text).toBe(
      "The owner delay, 601 s, may not exceed the recovery delay, 600 s.",
    );
    expect(brokenChangeRule({ ...NO_CHANGE, ownerDelaySeconds: 600 }, "both", "1", recovering)).toBeUndefined();
    // Recovery off bounds nothing.
    expect(brokenChangeRule({ ...NO_CHANGE, ownerDelaySeconds: 172_800 }, "both", "1", context())).toBeUndefined();
    // Above the network's bound too, the order of delays is what the node reports first.
    expect(brokenChangeRule({ ...NO_CHANGE, transferDelaySeconds: 172_801 }, "both", "1", context())?.text).toMatch(
      /may not exceed the owner delay/,
    );
  });

  it("refuses a config that names its own account before one that names an unlisted watchtower", () => {
    // The account is not listed either: naming itself is the rule the node checks first.
    expect(brokenChangeRule({ ...NO_CHANGE, watchtowers: [ME] }, "both", "1", context())?.refusal).toBe(
      "CONFIG_NAMES_ITSELF",
    );
    expect(brokenChangeRule({ ...NO_CHANGE, guardian: { set: ME } }, "both", "1", context())?.refusal).toBe(
      "CONFIG_NAMES_ITSELF",
    );
    expect(brokenChangeRule({ ...NO_CHANGE, watchtowers: [UNLISTED_WATCHTOWER] }, "both", "1", context())?.refusal).toBe(
      "WATCHTOWER_NOT_ON_WHITELIST",
    );
  });

  it("replaces a change that waits by a stronger signer set, or by the same one after the spacing", () => {
    const waiting = context({ pendingNotDue: PENDING });
    expect(brokenChangeRule(NO_CHANGE, "owner", "1", waiting)?.refusal).toBe("CHANGE_WEAKER_THAN_PENDING");
    // The spacing ends at 1,000 + 120 rounded up to the grid of 60: 1,140.
    expect(brokenChangeRule(NO_CHANGE, "both", "1", waiting)?.refusal).toBe("CHANGE_INSIDE_SPACING");
    expect(brokenChangeRule(NO_CHANGE, "both", "1", context({ pendingNotDue: PENDING, now: 1_139 }))?.refusal).toBe(
      "CHANGE_INSIDE_SPACING",
    );
    expect(brokenChangeRule(NO_CHANGE, "both", "1", context({ pendingNotDue: PENDING, now: 1_140 }))).toBeUndefined();
    const byOwner = context({ pendingNotDue: { ...PENDING, signerSet: "owner" } });
    expect(brokenChangeRule(NO_CHANGE, "both", "1", byOwner)).toBeUndefined();
  });

  it("caps the priority of a change, inclusive", () => {
    expect(brokenChangeRule(NO_CHANGE, "both", "10", context())).toBeUndefined();
    expect(brokenChangeRule(NO_CHANGE, "both", "11", context())?.refusal).toBe("PRIORITY_ABOVE_CAP");
  });
});

describe("the faults of a change", () => {
  it("are unavailable where the account cannot show them", () => {
    const fresh = { nonce: 0, pendingNotDue: undefined, insideSpacing: false };
    expect(changeFaultUnavailable("spentNonce", fresh)).toBe("The account has sent nothing yet, so it has no spent nonce.");
    expect(changeFaultUnavailable("weakerThanPending", fresh)).toBeDefined();
    expect(changeFaultUnavailable("insideSpacing", fresh)).toBeDefined();
    const waiting = { nonce: 3, pendingNotDue: PENDING, insideSpacing: true };
    expect(changeFaultUnavailable("spentNonce", waiting)).toBeUndefined();
    expect(changeFaultUnavailable("weakerThanPending", waiting)).toBeUndefined();
    expect(changeFaultUnavailable("insideSpacing", waiting)).toBeUndefined();
    // Past the spacing, a change of the same signers is accepted: the fault would show nothing.
    expect(changeFaultUnavailable("insideSpacing", { ...waiting, insideSpacing: false })).toBe(
      "The change that waits is past its spacing: a change of the same signers replaces it now.",
    );
    // A recovery waits: the fault would sign as the guardian alone, which the sheet does not.
    expect(changeFaultUnavailable("insideSpacing", { ...waiting, pendingNotDue: { ...PENDING, signerSet: "guardian" } })).toBe(
      "The change that waits is the guardian's alone, a recovery: this sheet signs only the owner's changes.",
    );
    expect(
      changeFaultUnavailable("weakerThanPending", { ...waiting, pendingNotDue: { ...PENDING, signerSet: "owner" } }),
    ).toBeDefined();
  });

  it("each gets the refusal the node's rules give it", () => {
    const at = context({ pendingNotDue: PENDING, now: 1_050 });
    const expectFor = (id: Parameters<typeof applyChangeFault>[0]) => {
      const faulty = applyChangeFault(id, draft(), at, DELAYS, PARAMS);
      return expectChangeAnswer(id, faulty, at, true, false).refusals;
    };
    expect(expectFor("spentNonce")).toEqual(["NONCE_EXPIRED"]);
    expect(expectFor("nonceAhead")).toEqual(["NONCE_AHEAD"]);
    expect(expectFor("transferDelayTooLong")).toEqual(["RULE_NOT_MET"]);
    expect(expectFor("namesItself")).toEqual(["CONFIG_NAMES_ITSELF"]);
    expect(expectFor("watchtowerNotListed")).toEqual(["WATCHTOWER_NOT_ON_WHITELIST"]);
    expect(expectFor("weakerThanPending")).toEqual(["CHANGE_WEAKER_THAN_PENDING"]);
    expect(expectFor("insideSpacing")).toEqual(["CHANGE_INSIDE_SPACING"]);
    expect(expectFor("badSignature")).toEqual(["INVALID_SIGNATURE"]);
    expect(expectFor("truncated")).toEqual(["MALFORMED_TRANSACTION"]);
    // Past the spacing, with no change waiting to refuse it, the cap is what is left.
    const free = context({ now: 2_000 });
    const capped = applyChangeFault("priorityAboveCap", draft(), free, DELAYS, PARAMS);
    expect(capped.priority).toBe("11");
    expect(expectChangeAnswer("priorityAboveCap", capped, free, true, false).refusals).toEqual(["PRIORITY_ABOVE_CAP"]);
  });

  it("puts the fault where it says, and leaves the rest of the change", () => {
    const at = context({ definition: { ...DEFINITION, watchtowers: [TOWER_B] } });
    const base = draft({ change: { ...NO_CHANGE, ownerDelaySeconds: 600 } });
    expect(applyChangeFault("namesItself", base, at, DELAYS, PARAMS).change).toEqual({
      ...NO_CHANGE,
      ownerDelaySeconds: 600,
      watchtowers: [TOWER_B, ME],
    });
    expect(applyChangeFault("watchtowerNotListed", base, at, DELAYS, PARAMS).change.watchtowers).toEqual([
      UNLISTED_WATCHTOWER,
      TOWER_B,
    ]);
    // On a full list, the fault's watchtower takes the place of the last, so the change still
    // names MAX_WATCHTOWERS and the refusal is the fault's.
    const full = Array.from({ length: MAX_WATCHTOWERS }, (_, index) => "0x" + (index + 16).toString(16).padStart(64, "0"));
    const fullAt = context({ definition: { ...DEFINITION, watchtowers: full } });
    expect(applyChangeFault("watchtowerNotListed", draft(), fullAt, DELAYS, PARAMS).change.watchtowers).toEqual(
      [...full.slice(0, MAX_WATCHTOWERS - 1), UNLISTED_WATCHTOWER].sort(),
    );
    expect(applyChangeFault("namesItself", draft(), fullAt, DELAYS, PARAMS).change.watchtowers).toHaveLength(MAX_WATCHTOWERS);
    expect(applyChangeFault("transferDelayTooLong", base, at, DELAYS, PARAMS).change.transferDelaySeconds).toBe(172_801);
    // With recovery on below it, the recovery delay rises too, so the refusal is the network's
    // bound on transfer delays and not the definition's order of delays.
    const recoverable = context({ definition: { ...DEFINITION, ownerDelaySeconds: 180, recoveryDelaySeconds: 180 } });
    const tooLong = applyChangeFault("transferDelayTooLong", draft(), recoverable, DELAYS, PARAMS);
    expect(tooLong.change).toMatchObject({
      transferDelaySeconds: 172_801,
      ownerDelaySeconds: 172_801,
      recoveryDelay: { after: 172_801 },
    });
    expect(brokenChangeRule(tooLong.change, tooLong.signerSet, tooLong.priority, recoverable)?.text).toBe(
      "The network's longest transfer delay is 2 days.",
    );
    // A recovery delay already above it, or recovery off, is left as it is.
    const off = context({ definition: { ...DEFINITION, recoveryDelaySeconds: null } });
    expect(applyChangeFault("transferDelayTooLong", draft(), off, DELAYS, PARAMS).change.recoveryDelay).toBeNull();
    expect(applyChangeFault("badSignature", base, at, DELAYS, PARAMS)).toEqual(base);
  });

  it("expects a change without faults accepted, and one the balance does not cover refused", () => {
    expect(expectChangeAnswer("none", draft(), context(), true, false)).toEqual({
      accepts: true,
      refusals: [],
      text: "Accepted.",
    });
    expect(expectChangeAnswer("none", draft(), context(), false, false).refusals).toEqual(["BALANCE_NOT_COVERED"]);
    expect(expectChangeAnswer("none", draft(), context(), true, true)).toMatchObject({ accepts: true, refusals: ["MARGIN_NOT_MET"] });
    // A priority of 0 raises nothing over the pool transaction it would replace.
    expect(expectChangeAnswer("none", draft({ priority: "0" }), context(), true, true)).toEqual({
      accepts: false,
      refusals: ["MARGIN_NOT_MET"],
      text: "Refused: it does not outbid the account's pool transaction.",
    });
    expect(
      expectChangeAnswer("none", draft(), context({ definition: { ...DEFINITION, guardian: null }, hasGuardian: false }), true, false)
        .refusals,
    ).toEqual(["SIGNER_SET_NOT_ALLOWED"]);
  });
});
