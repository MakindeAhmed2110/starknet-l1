import { describe, expect, it } from "vitest";

import { MAX_AMOUNT, formatAmount, formatDelta, formatStrkValue, offeredPrice, offeredPriceAtLeast, parseAmountInput } from "./amounts";

describe("STRK amounts", () => {
  it("keeps the smallest unit and groups only whole STRK", () => {
    expect(formatAmount("0")).toBe("0 STRK");
    expect(formatAmount("1")).toBe("0.000000000000000001 STRK");
    expect(formatAmount(1250000000000000000001n)).toBe("1,250.000000000000000001 STRK");
    expect(formatDelta(250000000000000000n)).toBe("+0.25 STRK");
    expect(formatDelta(-1n)).toBe("−0.000000000000000001 STRK");
    expect(formatDelta(0n)).toBe("0 STRK");
  });

  it("converts grouped and fractional inputs to exact base units", () => {
    expect(parseAmountInput(" 01,250.25 ")).toEqual({ amount: "1250250000000000000000" });
    expect(parseAmountInput("1_000")).toEqual({ amount: "1000000000000000000000" });
    expect(parseAmountInput(".5")).toEqual({ amount: "500000000000000000" });
    for (const amount of [1n, 1000000000n, 10n ** 18n, MAX_AMOUNT]) {
      expect(parseAmountInput(formatStrkValue(amount))).toEqual({ amount: amount.toString() });
    }
  });

  it("refuses what is not an amount to send", () => {
    expect(parseAmountInput("")).toEqual({ error: "empty" });
    expect(parseAmountInput("   ")).toEqual({ error: "empty" });
    for (const input of [".", "1.2.3", "1,5", "1.0000000000000000001"]) {
      expect(parseAmountInput(input)).toEqual({ error: "not-a-number" });
    }
    expect(parseAmountInput("-5")).toEqual({ error: "not-a-number" });
    expect(parseAmountInput("1e6")).toEqual({ error: "not-a-number" });
    expect(parseAmountInput("0")).toEqual({ error: "zero" });
    expect(parseAmountInput("0,000")).toEqual({ error: "zero" });
    expect(parseAmountInput(formatStrkValue(MAX_AMOUNT + 1n))).toEqual({ error: "too-large" });
  });
});

describe("offeredPrice", () => {
  it("offers twice the base price, and 1 at a base price of 0", () => {
    expect(offeredPrice("7")).toBe("14");
    expect(offeredPrice("0")).toBe("1");
    expect(offeredPrice("340282366920938463463374607431768211455")).toBe("680564733841876926926749214863536422910");
  });
});

describe("offeredPriceAtLeast", () => {
  it("offers twice the base price, or the priority where that is higher", () => {
    expect(offeredPriceAtLeast("7", "1")).toBe("14");
    expect(offeredPriceAtLeast("7", "14")).toBe("14");
    expect(offeredPriceAtLeast("7", "15")).toBe("15");
    expect(offeredPriceAtLeast("0", "0")).toBe("1");
    expect(offeredPriceAtLeast("0", "1001")).toBe("1001");
  });
});
