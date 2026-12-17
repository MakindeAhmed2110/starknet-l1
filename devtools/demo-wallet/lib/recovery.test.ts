import { describe, expect, it } from "vitest";

import {
  brokenRecoveryRule,
  expectRecoveryAnswer,
  keyInForce,
  recoveredPolicy,
  recoveryRowIndex,
  withRecoveryRow,
} from "./recovery";
import type { PolicyView } from "./signer/protocol";

const OLD = { schemeType: 2, publicKey: "0x" + "aa".repeat(32) };
const NEW = { schemeType: 2, publicKey: "0x" + "bb".repeat(32) };
const owner = { guardianRequired: false, ownerThreshold: 1, delay: 1 };
const both = { guardianRequired: true, ownerThreshold: 1, delay: 1 };
const recovery = { guardianRequired: true, ownerThreshold: 0, delay: 2 };
const policy: PolicyView = {
  keys: [{ slots: [OLD] }],
  transferTriplets: [both],
  changeConfigTriplets: [owner],
  guardian: "0x" + "00".repeat(32),
  watchers: [],
  thresholdAsGuardian: 1,
  thresholdAsWatcher: null,
};
const params = { maxConfigChangeTip: "10", maxAlertTip: "10" };

describe("recovery rules", () => {
  it("finds the first change rule the guardian signs alone", () => {
    expect(recoveryRowIndex(policy)).toBeUndefined();
    expect(recoveryRowIndex({ ...policy, changeConfigTriplets: [owner, both, recovery] })).toBe(2);
  });

  it("adds a recovery rule after the change rules, keeps one already there, and removes it", () => {
    const on = withRecoveryRow(policy, true, 1);
    expect(on.changeConfigTriplets).toEqual([owner, { guardianRequired: true, ownerThreshold: 0, delay: 1 }]);
    const held = { ...policy, changeConfigTriplets: [recovery, owner] };
    expect(withRecoveryRow(held, true, 1)).toBe(held);
    expect(withRecoveryRow(held, false, 1).changeConfigTriplets).toEqual([owner]);
    expect(withRecoveryRow(policy, false, 1)).toBe(policy);
  });

  it("proposes the policy with the new key as its one key", () => {
    expect(recoveredPolicy({ ...policy, keys: [{ slots: [OLD] }, { slots: [NEW] }] }, NEW)).toEqual({
      ...policy,
      keys: [{ slots: [NEW] }],
    });
  });

  it("chooses the newest candidate whose key the policy names", () => {
    const first = { name: "first", keySlot: NEW };
    const second = { name: "second", keySlot: NEW };
    const other = { name: "other", keySlot: { ...NEW, schemeType: 3 } };
    expect(keyInForce(policy, [first, second])).toBeUndefined();
    expect(keyInForce(recoveredPolicy(policy, NEW), [first, second, other])).toBe(second);
  });

  it("names the rule a recovery breaks, in the node's order", () => {
    const withRecovery = { ...policy, changeConfigTriplets: [owner, recovery] };
    const context = { policy: withRecovery, nonce: 4, pending: undefined, now: 2_000, params };
    expect(brokenRecoveryRule(1, "1", context)).toBeUndefined();
    expect(brokenRecoveryRule(2, "1", context)?.refusal).toBe("INVALID_TRIPLET_INDEX");
    expect(brokenRecoveryRule(0, "1", context)?.refusal).toBe("SIGNATURE_COUNT_MISMATCH");
    expect(brokenRecoveryRule(1, "11", context)?.refusal).toBe("PRIORITY_ABOVE_CAP");
    expect(expectRecoveryAnswer(1, "1", context, false, false).refusals).toEqual(["BALANCE_NOT_COVERED"]);
    // A change waits: the recovery, a change too, replaces it under the same rules as an owner's.
    const waiting = { proposedConfig: policy, tripletIndex: 0, requestedAt: 1_900, expectedActivationAt: 2_500 };
    expect(brokenRecoveryRule(1, "1", { ...context, pending: { ...waiting, ownDueAt: 2_500 } })?.refusal)
      .toBe("CHANGE_DELAY_LONGER_THAN_PENDING");
    expect(brokenRecoveryRule(1, "1", { ...context, pending: { ...waiting, ownDueAt: 3_700 } })?.refusal)
      .toBe("CHANGE_REPLACEMENT_TOO_EARLY");
    expect(brokenRecoveryRule(1, "1", { ...context, now: 2_200, pending: { ...waiting, ownDueAt: 3_700 } })).toBeUndefined();
    expect(expectRecoveryAnswer(1, "1", context, true, false)).toMatchObject({ accepts: true, refusals: [] });
  });
});
