// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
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

  it("highlights only the fields that changed inside a rule", () => {
    const before = policyOfKeys(["aa"]);
    const after = { ...before, transferTriplets: [{ ...before.transferTriplets[0]!, guardianRequired: true }] };
    renderComparison(before, after);
    expect(screen.getByText("Guardian required")).toBeTruthy();
    expect(screen.getByText("No guardian required")).toBeTruthy();
    expect(screen.queryByText(/1 owner|10 min/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Full policy" }));
    expect(screen.getByText("1 owner and guardian · 10 min")).toBeTruthy();
  });

  it("shows only additions even when sorting moves the existing key", () => {
    renderComparison(policyOfKeys(["bb"]), policyOfKeys(["aa", "bb", "cc"]));
    expect(screen.queryByText("0x" + "bb".repeat(32))).toBeNull();
    expect(screen.getAllByRole("button", { name: /Copy proposed public key/ })).toHaveLength(2);
    expect(screen.queryByRole("button", { name: /Copy current public key/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Full policy" }));
    expect(screen.getByText("0x" + "bb".repeat(32))).toBeTruthy();
    expect(screen.getAllByRole("button", { name: /Copy proposed public key/ })).toHaveLength(3);
  });

  it("shows a changed backup without marking its primary as replaced", () => {
    const paired = (byte: string) => {
      const policy = policyOfKeys(["aa"]);
      policy.keys[0]!.slots.push({ schemeType: 1, publicKey: "0x" + byte.repeat(32) });
      return policy;
    };
    renderComparison(paired("bb"), paired("cc"));
    expect(screen.queryByText("0x" + "aa".repeat(32))).toBeNull();
    expect(screen.getByRole("button", { name: /Copy current public key · Backup/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Copy proposed public key · Backup/ })).toBeTruthy();
  });

  it("says the one proposed key takes over when a change replaces the key", () => {
    renderComparison(policyOfKeys(["0a"]), policyOfKeys(["0b"]));
    expect(screen.getByText("The account address stays the same. The proposed key takes over when the policy activates.")).toBeTruthy();
  });

  it("says the proposed keys take over when a change proposes several", () => {
    renderComparison(policyOfKeys(["0a", "0b", "0c"]), policyOfKeys(["0d", "0e", "0f"]));
    expect(screen.getByText("The account address stays the same. The proposed keys take over when the policy activates.")).toBeTruthy();
  });
});
