import { describe, expect, it } from "vitest";

import { forkPaths } from "./forks";
import { NodeApiError, parseForks } from "./nodeApi";

const hash = (n: number) => "0x" + n.toString(16).padStart(64, "0");
const parent = { height: 10, hash: hash(10), parentHash: hash(9) };
const a = { height: 11, hash: hash(11), parentHash: parent.hash };
const b = { height: 12, hash: hash(12), parentHash: a.hash };
const c = { height: 12, hash: hash(13), parentHash: a.hash };
const d = { height: 13, hash: hash(14), parentHash: c.hash };

describe("fork snapshots", () => {
  const head = { height: "11", hash: hash(15) };
  const block = { height: "11", hash: a.hash, parent_hash: parent.hash };
  const snapshot = { head, blocks: [block], truncated: false };

  it("reads decimal heights and parent links and enforces the response limit", () => {
    expect(parseForks(snapshot)).toEqual({ head: { ...head, height: 11 }, blocks: [a], truncated: false });
    expect(parseForks({ ...snapshot, blocks: Array(64).fill(block) }).blocks).toHaveLength(64);
    for (const invalid of [
      { blocks: Array(65).fill(block) }, { truncated: 1 }, { head: { ...head, hash: "0x00" } },
      { blocks: [{ ...block, height: "-1" }] }, { blocks: [{ ...block, parent_hash: undefined }] },
    ]) expect(() => parseForks({ ...snapshot, ...invalid })).toThrow(NodeApiError);
  });

  it("keeps taller branches and shares nested parents without attaching by height", () => {
    expect(forkPaths([a, b, c, d], [parent])).toEqual([[d, c, a], [b, a]]);
    expect(forkPaths([b, c], [{ ...b, hash: hash(17), parentHash: hash(16) }])).toEqual([[b], [c]]);
  });

  it("rejects inconsistent paths, including cycles and duplicate blocks", () => {
    for (const blocks of [[a, a], [parent], [b], [a, d], [{ ...a, parentHash: a.hash }]]) {
      expect(() => forkPaths(blocks, [parent])).toThrow();
    }
    const boundary = { ...a, hash: hash(41) };
    for (const parentHash of [a.hash, b.hash]) {
      expect(() => forkPaths([{ ...a, parentHash }, b], [boundary])).toThrow(/Inconsistent/);
    }
  });
});
