import { describe, expect, it } from "vitest";

import { type Cast, MAX_CAST_BYTES, MAX_CAST_ENTRIES, castJson, parseCast } from "./cast";

const ADDRESS = "0x" + "0a".repeat(32);
const cast: Cast = {
  ownAccounts: [{ label: "My account 1", scheme: "SLH-BLAKE2s-128s", seed: "0x" + "0b".repeat(48), address: ADDRESS, createdAt: 1 }],
  watched: [
    { address: ADDRESS, index: undefined },
    { address: "0x" + "0c".repeat(32), index: 504 },
  ],
  replacementKeys: [
    { address: ADDRESS, scheme: "SLH-BLAKE2s-128s", seed: "0x" + "0d".repeat(48), createdAt: 2 },
    { address: ADDRESS, scheme: "SLH-BLAKE2s-128s", seed: "0x" + "0e".repeat(48), createdAt: 3, refused: true },
  ],
};

/** The file of `cast` with `edit` applied to its parsed JSON. */
function edited(edit: (value: Record<string, any>) => void): string {
  const value = JSON.parse(castJson(cast));
  edit(value);
  return JSON.stringify(value);
}

describe("parseCast", () => {
  it("reads back what castJson writes", () => {
    expect(parseCast(castJson(cast))).toEqual(cast);
  });

  it("reads an empty cast", () => {
    expect(parseCast('{"ownAccounts":[],"watched":[],"replacementKeys":[]}')).toEqual({
      ownAccounts: [], watched: [], replacementKeys: [],
    });
  });

  it("names what is wrong with a file it refuses", () => {
    expect(() => parseCast("not json")).toThrow("The file is not JSON.");
    expect(() => parseCast(castJson(cast).slice(0, -10))).toThrow("The file is not JSON.");
    expect(() => parseCast("[]")).toThrow("The file is not an object.");
    expect(() => parseCast(edited((value) => delete value.watched))).toThrow("watched is not a list.");
    expect(() => parseCast(edited((value) => (value.ownAccounts[0].seed = "0xABCD")))).toThrow(
      "ownAccounts[0]: seed is not 0x and lowercase hex.",
    );
    expect(() => parseCast(edited((value) => (value.ownAccounts[0].seed = "0xabc")))).toThrow(
      "ownAccounts[0]: seed is not 0x and lowercase hex.",
    );
    expect(() => parseCast(edited((value) => (value.watched[1].address = ADDRESS.slice(0, 64))))).toThrow(
      "watched[1]: address is not 0x and 64 lowercase hex digits.",
    );
    expect(() => parseCast(edited((value) => (value.watched[1].index = -1)))).toThrow("watched[1]: index is not a whole number.");
    expect(() => parseCast(edited((value) => (value.replacementKeys[1].refused = false)))).toThrow(
      "replacementKeys[1]: refused is neither true nor absent.",
    );
    expect(() => parseCast(edited((value) => (value.ownAccounts[0].createdAt = 1.5)))).toThrow(
      "ownAccounts[0]: createdAt is not a time in milliseconds.",
    );
    expect(() => parseCast(edited((value) => (value.ownAccounts[0].label = "")))).toThrow("ownAccounts[0]: label is not a text.");
    expect(() => parseCast(edited((value) => (value.watched[0] = null)))).toThrow("watched[0] is not an object.");
  });

  it("takes a file of the largest size and entry count, and refuses one past either", () => {
    const most = Array.from({ length: MAX_CAST_ENTRIES }, () => ({ address: ADDRESS }));
    expect(parseCast(JSON.stringify({ ownAccounts: [], watched: most, replacementKeys: [] })).watched).toHaveLength(MAX_CAST_ENTRIES);
    expect(() => parseCast(JSON.stringify({ ownAccounts: [], watched: [...most, { address: ADDRESS }], replacementKeys: [] })))
      .toThrow(`watched has over ${MAX_CAST_ENTRIES} entries.`);
    const padded = (length: number) => {
      const body = '{"ownAccounts":[],"watched":[],"replacementKeys":[]}';
      return body + " ".repeat(length - body.length);
    };
    expect(parseCast(padded(MAX_CAST_BYTES)).watched).toEqual([]);
    expect(() => parseCast(padded(MAX_CAST_BYTES + 1))).toThrow(`The file is over ${MAX_CAST_BYTES} bytes.`);
    // A character of two bytes counts as two: this text is MAX_CAST_BYTES characters but one byte more.
    expect(() => parseCast(padded(MAX_CAST_BYTES).slice(0, -1) + "é")).toThrow(`The file is over ${MAX_CAST_BYTES} bytes.`);
  });
});
