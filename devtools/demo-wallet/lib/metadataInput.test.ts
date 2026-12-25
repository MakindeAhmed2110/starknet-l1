import { describe, expect, it } from "vitest";

import { parseMetadataInput } from "./metadataInput";

const REFUSED = { kind: "invalid", reason: "Metadata is 0x and 64 hex digits, or left empty for none." };

describe("parseMetadataInput", () => {
  it("reads nothing typed as no metadata", () => {
    expect(parseMetadataInput("")).toEqual({ kind: "none" });
    expect(parseMetadataInput("  \t")).toEqual({ kind: "none" });
  });

  it("reads 0x and 64 hex digits in either case, and lowers them", () => {
    const typed = "0x" + "aB".repeat(32);
    expect(parseMetadataInput(` ${typed} `)).toEqual({ kind: "metadata", metadata: "0x" + "ab".repeat(32) });
  });

  it("reads 64 zeros as metadata, not as none", () => {
    const zeros = "0x" + "00".repeat(32);
    expect(parseMetadataInput(zeros)).toEqual({ kind: "metadata", metadata: zeros });
  });

  it("refuses a value of another length, without padding or cutting it", () => {
    expect(parseMetadataInput("0x" + "ab".repeat(31))).toEqual(REFUSED);
    expect(parseMetadataInput("0x" + "ab".repeat(32) + "c")).toEqual(REFUSED);
    expect(parseMetadataInput("0x" + "ab".repeat(33))).toEqual(REFUSED);
    expect(parseMetadataInput("0x")).toEqual(REFUSED);
  });

  it("refuses digits without 0x, and what is not hex", () => {
    expect(parseMetadataInput("ab".repeat(32))).toEqual(REFUSED);
    expect(parseMetadataInput("0x" + "zz".repeat(32))).toEqual(REFUSED);
    expect(parseMetadataInput("order 17")).toEqual(REFUSED);
  });
});
