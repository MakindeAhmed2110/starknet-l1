// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { PolicyView } from "@/lib/signer/protocol";

import { PolicyComparison } from "./PolicyComparison";

/** A policy of one key for each of `bytes`, with one owner rule and one guardian. */
const policyOfKeys = (bytes: string[]): PolicyView => ({
  keys: bytes.map((byte) => ({ slots: [{ schemeType: 2, publicKey: "0x" + byte.repeat(32) }] })),
  transferTriplets: [{ guardianRequired: false, ownerThreshold: 1, delay: 1 }],
  changePolicyTriplets: [{ guardianRequired: true, ownerThreshold: 0, delay: 1 }],
  guardian: "0x" + "00".repeat(32),
  watchers: [],
  thresholdAsGuardian: 1,
  thresholdAsWatcher: null,
});

function renderComparison(before: PolicyView, after: PolicyView) {
  render(
    <PolicyComparison account="Account 1" cancelOnly={false} before={before} after={after}
      labelOf={(address) => address} guardianReview />,
  );
}

describe("PolicyComparison", () => {
  afterEach(cleanup);

  it("says the one proposed key takes over when a change replaces the key", () => {
    renderComparison(policyOfKeys(["0a"]), policyOfKeys(["0b"]));
    expect(screen.getByText("The account address stays the same. The proposed key takes over when the policy activates.")).toBeTruthy();
  });

  it("says the proposed keys take over when a change proposes several", () => {
    renderComparison(policyOfKeys(["0a", "0b", "0c"]), policyOfKeys(["0d", "0e", "0f"]));
    expect(screen.getByText("The account address stays the same. The proposed keys take over when the policy activates.")).toBeTruthy();
  });
});
