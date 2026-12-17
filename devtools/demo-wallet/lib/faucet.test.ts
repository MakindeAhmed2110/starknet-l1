import { describe, expect, it } from "vitest";

import { fundedAccountsSetting, isFaucetBusy, peopleAccounts } from "./faucet";

describe("fundedAccountsSetting", () => {
  it("takes a whole number of at least 2", () => {
    expect(fundedAccountsSetting("256")).toBe(256);
    expect(fundedAccountsSetting("2")).toBe(2);
  });

  it("falls back to dev-01's 512 for anything else", () => {
    expect(fundedAccountsSetting(undefined)).toBe(512);
    expect(fundedAccountsSetting("")).toBe(512);
    expect(fundedAccountsSetting(" ")).toBe(512);
    expect(fundedAccountsSetting("abc")).toBe(512);
    expect(fundedAccountsSetting("1")).toBe(512);
    expect(fundedAccountsSetting("0")).toBe(512);
    expect(fundedAccountsSetting("-5")).toBe(512);
    expect(fundedAccountsSetting("2.5")).toBe(512);
  });
});

describe("peopleAccounts", () => {
  it("leaves dev-01's last twelve of 512 to people, offering all but the faucet, at 510", () => {
    // An account of odd index has a guardian, account 0, whose key the wallet co-signs with.
    expect(peopleAccounts(512, undefined)).toEqual({
      first: 500,
      last: 511,
      faucet: 510,
      pickable: [500, 501, 502, 503, 504, 505, 506, 507, 508, 509, 511],
    });
  });

  it("follows a devnet that funds another number of accounts", () => {
    expect(peopleAccounts(256, undefined)).toEqual({
      first: 244,
      last: 255,
      faucet: 254,
      pickable: [244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 255],
    });
    // A last account of even index is the faucet itself.
    expect(peopleAccounts(255, undefined)).toEqual({
      first: 243,
      last: 254,
      faucet: 254,
      pickable: [243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253],
    });
  });

  it("takes all of a devnet with fewer accounts than the range", () => {
    expect(peopleAccounts(3, undefined)).toEqual({ first: 0, last: 2, faucet: 2, pickable: [0, 1] });
    expect(peopleAccounts(2, undefined)).toEqual({ first: 0, last: 1, faucet: 0, pickable: [1] });
  });

  it("puts the faucet where the deployment says, if that account is funded, a person's and even", () => {
    expect(peopleAccounts(512, 504)).toEqual({
      first: 500,
      last: 511,
      faucet: 504,
      pickable: [500, 501, 502, 503, 505, 506, 507, 508, 509, 510, 511],
    });
    // An odd one has a guardian and its transfers wait; outside the people's range the load
    // wallet would race the faucet for nonces.
    expect(peopleAccounts(512, 505).faucet).toBe(510);
    expect(peopleAccounts(512, 100).faucet).toBe(510);
    expect(peopleAccounts(256, 510).faucet).toBe(254);
    expect(peopleAccounts(256, -1).faucet).toBe(254);
    expect(peopleAccounts(256, Number.NaN).faucet).toBe(254);
  });
});


describe("isFaucetBusy", () => {
  it("is false for an accepted mint", () => {
    expect(isFaucetBusy({ kind: "accepted", hash: "0x01", where: "pool" })).toBe(false);
  });

  it("reads the refusal code when the node gives one", () => {
    expect(isFaucetBusy({ kind: "refused", reason: "anything", code: "NONCE_TOO_LOW" })).toBe(true);
    expect(isFaucetBusy({ kind: "refused", reason: "anything", code: "NONCE_TOO_HIGH" })).toBe(true);
    expect(isFaucetBusy({ kind: "refused", reason: "anything", code: "REPLACEMENT_UNDERPRICED" })).toBe(true);
    expect(isFaucetBusy({ kind: "refused", reason: "nonce", code: "INVALID_SIGNATURE" })).toBe(false);
    expect(isFaucetBusy({ kind: "refused", reason: "pool", code: "INSUFFICIENT_FUNDS" })).toBe(false);
    expect(isFaucetBusy({ kind: "refused", reason: "pool", code: "POOL_FULL" })).toBe(false);
  });

  it("reads the reason when the node gives no code", () => {
    expect(isFaucetBusy({ kind: "refused", reason: "nonce 6 is expired", code: undefined })).toBe(true);
    expect(isFaucetBusy({ kind: "refused", reason: "the pool holds a transaction of this account", code: undefined })).toBe(true);
    expect(isFaucetBusy({ kind: "refused", reason: "price and priority must be 10% higher to replace", code: undefined })).toBe(true);
    expect(isFaucetBusy({ kind: "refused", reason: "the signature does not verify", code: undefined })).toBe(false);
    expect(isFaucetBusy({ kind: "refused", reason: "the balance does not cover it", code: undefined })).toBe(false);
  });
});
