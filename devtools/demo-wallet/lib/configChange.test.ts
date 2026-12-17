import { describe, expect, it } from "vitest";

import {
  CHANGE_FAULTS, type ChangeContext, type ChangeDraft, type ChangeFaultId,
  applyChangeFault, brokenChangeRule, changeFaultUnavailable, changeFrom, delayText,
  describeChange, describeRule, expectChangeAnswer, formOf,
} from "./configChange";
import type { PolicyView } from "./signer/protocol";

const address = (n: number) => "0x" + n.toString(16).padStart(64, "0");
const row = { guardianRequired: false, ownerThreshold: 1, delay: 1 };
const policy: PolicyView = {
  keys: [{ slots: [{ schemeType: 2, publicKey: address(1) }, { schemeType: 1, publicKey: address(2) }] }],
  transferTriplets: [row],
  changeConfigTriplets: [row, { ...row, delay: 2 }, { ...row, guardianRequired: true, delay: 0 }],
  guardian: address(3), watchers: [], thresholdAsGuardian: 1, thresholdAsWatcher: null,
};
const context: ChangeContext = {
  address: address(4), nonce: 4, policy, now: 1299,
  params: { maxAlertTip: "10", maxConfigChangeTip: "10" },
  pending: { proposedConfig: policy, tripletIndex: 0, requestedAt: 1000, ownDueAt: 1600, expectedActivationAt: 8200 },
};
const draft: ChangeDraft = {
  proposedConfig: policy, signingMode: "owner", tripletIndex: 0, nonce: 4, priority: "1",
};

describe("complete policy changes", () => {
  it("reproduces the active policy when cancelling", () => {
    expect(changeFrom(policy, formOf(policy))).toEqual(policy);
  });

  it("orders watchers and preserves slot and triplet order", () => {
    const proposed = changeFrom(policy, { ...formOf(policy), transferDelay: 3, watchers: [address(7), address(2)] });
    expect(proposed.watchers).toEqual([address(2), address(7)]);
    expect(proposed.keys).toEqual(policy.keys);
    expect(proposed.changeConfigTriplets).toEqual(policy.changeConfigTriplets);
    expect(proposed.transferTriplets).toEqual([{ ...row, delay: 3 }]);
  });

  it("changes only the first config delay", () => {
    const proposed = changeFrom(policy, { ...formOf(policy), changeDelay: 11 });
    expect(proposed.changeConfigTriplets.slice(1)).toEqual(policy.changeConfigTriplets.slice(1));
    expect(proposed.changeConfigTriplets[0]?.delay).toBe(11);
  });

  it("opts in to alerts with one key and disables them with null", () => {
    const enabled = changeFrom(policy, { ...formOf(policy), alerts: true });
    expect(enabled.thresholdAsWatcher).toBe(1);
    expect(changeFrom(enabled, formOf(policy))).toEqual(policy);
  });

  it("adds a recovery rule that waits as the first change rule does, and removes it", () => {
    expect(formOf(policy).recovery).toBe(false);
    const on = changeFrom(policy, { ...formOf(policy), changeDelay: 3, recovery: true });
    expect(on.changeConfigTriplets).toEqual([
      { ...row, delay: 3 }, { ...row, delay: 2 }, { ...row, guardianRequired: true, delay: 0 },
      { guardianRequired: true, ownerThreshold: 0, delay: 3 },
    ]);
    expect(formOf(on).recovery).toBe(true);
    expect(changeFrom(on, { ...formOf(on), recovery: false }).changeConfigTriplets).toEqual(on.changeConfigTriplets.slice(0, 3));
    // Unchanged, a recovery rule already there stays as it is.
    expect(changeFrom(on, formOf(on))).toEqual(on);
  });

  it("describes the selected rules and the guardian", () => {
    expect(describeRule({ ...row, guardianRequired: true, ownerThreshold: 0 })).toContain("Guardian");
    expect(describeChange(policy, () => "Account 0")).toContain("Guardian · Account 0");
    expect(delayText(1)).toBe("10 min");
  });
});

describe("replacing a pending proposal", () => {
  it("allows an equal base delay at exactly five minutes, regardless of watcher extension", () => {
    expect(brokenChangeRule(draft, context)?.refusal).toBe("CHANGE_REPLACEMENT_TOO_EARLY");
    expect(brokenChangeRule(draft, { ...context, now: 1300 })).toBeUndefined();
  });

  it("rejects a longer base delay even after five minutes", () => {
    expect(brokenChangeRule({ ...draft, tripletIndex: 1 }, { ...context, now: 1500 })?.refusal)
      .toBe("CHANGE_DELAY_LONGER_THAN_PENDING");
  });

  it("permits a shorter delay immediately", () => {
    expect(brokenChangeRule({ ...draft, tripletIndex: 2, signingMode: "both" }, context)).toBeUndefined();
  });

  it("checks signatures and index against the active policy", () => {
    expect(brokenChangeRule({ ...draft, tripletIndex: 2 }, context)?.refusal).toBe("SIGNATURE_COUNT_MISMATCH");
    expect(brokenChangeRule({ ...draft, tripletIndex: 5 }, context)?.refusal).toBe("INVALID_TRIPLET_INDEX");
  });

  it("allows an account to follow itself but disallows self guardianship", () => {
    const noPending = { ...context, pending: undefined };
    expect(brokenChangeRule({ ...draft, proposedConfig: { ...policy, watchers: [context.address] } }, noPending)).toBeUndefined();
    expect(brokenChangeRule({ ...draft, proposedConfig: { ...policy, guardian: context.address } }, noPending)?.refusal)
      .toBe("INVALID_ACCOUNT_CONFIG");
  });

  it("checks the pending change before the priority cap", () => {
    const aboveCap = { ...draft, priority: "11" };
    expect(brokenChangeRule(aboveCap, context)?.refusal).toBe("CHANGE_REPLACEMENT_TOO_EARLY");
    expect(brokenChangeRule({ ...aboveCap, tripletIndex: 1 }, context)?.refusal)
      .toBe("CHANGE_DELAY_LONGER_THAN_PENDING");
  });

  it("accepts the tip cap exactly", () => {
    const noPending = { ...context, pending: undefined };
    expect(brokenChangeRule({ ...draft, priority: "10" }, noPending)).toBeUndefined();
    expect(brokenChangeRule({ ...draft, priority: "11" }, noPending)?.refusal).toBe("PRIORITY_ABOVE_CAP");
  });
});

describe("config faults", () => {
  it("keeps each option distinct", () => {
    expect(new Set(CHANGE_FAULTS.map((fault) => fault.id)).size).toBe(CHANGE_FAULTS.length);
  });

  it("requires a pending request for replacement faults", () => {
    for (const id of ["longerDelay", "insideSpacing"] as const) {
      expect(changeFaultUnavailable(id, { ...context, pending: undefined })).toBeDefined();
      expect(changeFaultUnavailable(id, context)).toBeUndefined();
    }
  });

  it("predicts the refusal for each injected fault", () => {
    const expected: Record<Exclude<ChangeFaultId, "none">, string> = {
      longerDelay: "CHANGE_DELAY_LONGER_THAN_PENDING", insideSpacing: "CHANGE_REPLACEMENT_TOO_EARLY",
      spentNonce: "NONCE_TOO_LOW", nonceAhead: "NONCE_TOO_HIGH", namesItself: "INVALID_ACCOUNT_CONFIG",
      unknownRule: "INVALID_TRIPLET_INDEX", withoutGuardian: "SIGNATURE_COUNT_MISMATCH",
      truncated: "MALFORMED_TRANSACTION", badSignature: "INVALID_SIGNATURE", priorityAboveCap: "PRIORITY_ABOVE_CAP",
    };
    for (const { id } of CHANGE_FAULTS) {
      if (id === "none") continue;
      // Isolate the cap fault from the earlier replacement check.
      const scenario = id === "priorityAboveCap" ? { ...context, pending: undefined } : context;
      const sent = applyChangeFault(id, draft, scenario);
      expect(expectChangeAnswer(id, sent, scenario, true, false).refusals).toEqual([expected[id]]);
    }
  });

  it("leaves the active policy intact when injecting a fault", () => {
    const sent = applyChangeFault("namesItself", draft, context);
    expect(sent.proposedConfig.guardian).toBe(context.address);
    expect(policy.guardian).toBe(address(3));
  });

  it("distinguishes insufficient balance from a valid request", () => {
    const free = { ...context, pending: undefined };
    expect(expectChangeAnswer("none", draft, free, true, false).accepts).toBe(true);
    expect(expectChangeAnswer("none", draft, free, false, false).refusals).toEqual(["INSUFFICIENT_FUNDS"]);
  });
});
