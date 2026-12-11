import { describe, expect, it } from "vitest";

import { formatDuration } from "./duration";

describe("formatDuration", () => {
  it("names a devnet's delays in their largest two units", () => {
    expect(formatDuration(0)).toBe("0 s");
    expect(formatDuration(119)).toBe("119 s");
    expect(formatDuration(180)).toBe("3 min");
    expect(formatDuration(7_199)).toBe("119 min");
    expect(formatDuration(7_200)).toBe("2 h");
    expect(formatDuration(9_000)).toBe("2 h 30 min");
    expect(formatDuration(172_800)).toBe("2 days");
    expect(formatDuration(176_400)).toBe("2 days 1 h");
  });

  it("reads a negative or fractional time as whole seconds from 0", () => {
    expect(formatDuration(-5)).toBe("0 s");
    expect(formatDuration(59.6)).toBe("60 s");
  });
});
