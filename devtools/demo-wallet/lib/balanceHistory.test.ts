import { describe, expect, it } from "vitest";

import { MAX_CHANGES_KEPT, balanceChange, recoverBalance, rewindBalance, withChange, withSnapshot } from "./balanceHistory";

describe("balanceChange", () => {
  it("is nothing for a first read or an unchanged account", () => {
    const read = { balance: "1000", nonce: 3, height: 10, hash: "0x10" };
    expect(balanceChange(undefined, read, 0)).toBeUndefined();
    expect(balanceChange(read, { ...read, height: 11 }, 0)).toBeUndefined();
  });

  it("records a payment out with its exact delta and the nonce move", () => {
    const change = balanceChange(
      { balance: "1000000000000000", nonce: 3, height: 10, hash: "0x10" },
      { balance: "999999999643904", nonce: 4, height: 11, hash: "0x11" },
      1_700_000_000_000,
    );
    expect(change).toEqual({
      height: 11,
      blockHash: "0x11",
      heightBefore: 10,
      delta: "-356096",
      balance: "999999999643904",
      nonceBefore: 3,
      nonceAfter: 4,
      seenAt: 1_700_000_000_000,
    });
  });

  it("records a payment in, which leaves the nonce as it was", () => {
    const change = balanceChange(
      { balance: "5", nonce: 0, height: 10, hash: "0x10" },
      { balance: "250005", nonce: 0, height: 12, hash: "0x12" },
      7,
    );
    expect(change?.delta).toBe("250000");
    expect(change?.height).toBe(12);
  });

  it("computes deltas beyond 2^53 exactly", () => {
    const change = balanceChange(
      { balance: "340282366920938463463374607431768211455", nonce: 0, height: 1, hash: "0x1" },
      { balance: "1", nonce: 0, height: 2, hash: "0x2" },
      0,
    );
    expect(change?.delta).toBe("-340282366920938463463374607431768211454");
  });
});

describe("withSnapshot", () => {
  it("keeps unchanged heads as bounded baselines and discards changes above the shared head", () => {
    const first = { balance: "100", nonce: 0, height: 1, hash: "0x01" };
    let history = withSnapshot(undefined, first, 1);
    for (let height = 2; height < 100; height++) {
      const read = { ...first, height, hash: "0x" + height.toString(16), balance: "110" };
      history = withSnapshot(withSnapshot(history, read, height), read, height);
    }
    expect(history.history).toHaveLength(MAX_CHANGES_KEPT);
    const paid = withSnapshot(history, { ...first, height: 100, hash: "0x64", balance: "10" }, 100);
    const rewound = rewindBalance(paid, new Map([[99, "0x63"]]), 101);
    expect(rewound.last).toEqual(history.last);
    expect(rewound.changes).toEqual(history.changes);
    // Change rows can outlive individual snapshots and still prove a common balance.
    const older = rewindBalance(paid, new Map([[2, "0x2"]]), 101);
    expect(older.last).toEqual({ height: 2, hash: "0x2", balance: "110", nonce: 0 });
    expect(older.changes).toEqual(history.changes);
    // A hash from the other branch at the same height cannot serve as a baseline.
    const unknown = rewindBalance(paid, new Map([[99, "0xff"]]), 101);
    const restored = withSnapshot(unknown, { ...first, height: 102, hash: "0x66" }, 102);
    expect(restored.incompleteThrough).toBe(102);
    expect(restored.changes).toEqual([]);
  });

  it("recovers shared history when a later block batch locates the fork", () => {
    const first = { height: 8, hash: "0x08", balance: "990", nonce: 4 };
    const shared = { ...first, height: 9, hash: "0x09", balance: "1000" };
    const common = withSnapshot(withSnapshot(undefined, first, 1), shared, 2);
    const paid = withSnapshot(common, { ...first, height: 10, hash: "0x10", balance: "900" }, 3);
    const winner = { ...first, height: 12, hash: "0x12", balance: "1020" };
    // Only the high blocks came back. Hide the uncertain rows while checking their parents.
    const partial = rewindBalance(paid, new Map(), 12);
    expect(partial.changes).toEqual([]);
    expect(partial.incompleteThrough).toBe(12);
    const fresh = withSnapshot(partial, winner, 4);
    // A matching new head cannot replace the still-unverified older baseline.
    const stillPartial = rewindBalance(fresh, new Map([[12, winner.hash]]), 12);
    expect(stillPartial.incompleteThrough).toBe(12);
    const retry = rewindBalance(stillPartial, new Map([[9, shared.hash], [12, winner.hash]]), 12);
    const restored = withSnapshot(retry, winner, 5);
    expect(restored.incompleteThrough).toBeUndefined();
    expect(restored.changes.map((change) => change.delta)).toEqual(["20", "10"]);
    const later = withSnapshot(fresh, { ...winner, height: 13, hash: "0x13", balance: "1025" }, 6);
    const linked = new Map([[9, shared.hash], [12, winner.hash], [13, "0x13"]]);
    const recovered = recoverBalance(later, linked, 7);
    expect(recovered.changes.map((change) => change.delta)).toEqual(["5", "20", "10"]);
    expect(recovered.changes[0]?.seenAt).toBe(6);
    // An account read can already be at 13 while the head poll still names 12.
    linked.delete(13);
    expect(recoverBalance(later, linked, 7)).toEqual(recovered);
    linked.set(13, "0xff");
    expect(recoverBalance(later, linked, 7)).toBe(later);
  });

  it("applies a read of the same or a newer head, with its change", () => {
    const first = withSnapshot(undefined, { balance: "100", nonce: 0, height: 10, hash: "0x10" }, 1);
    expect(first).toEqual({ last: { balance: "100", nonce: 0, height: 10, hash: "0x10" }, changes: [] });
    const second = withSnapshot(first, { balance: "150", nonce: 0, height: 12, hash: "0x12" }, 2);
    expect(second?.last).toEqual({ balance: "150", nonce: 0, height: 12, hash: "0x12" });
    expect(second?.changes.map((change) => [change.height, change.delta])).toEqual([[12, "50"]]);
  });

  it("takes a read at a lower head as the account now is, and records no change", () => {
    // A devnet that started over, or a reorganization to a shorter chain.
    const before = withSnapshot(
      withSnapshot(undefined, { balance: "100", nonce: 0, height: 11, hash: "0x11" }, 1),
      { balance: "150", nonce: 1, height: 12, hash: "0x12" },
      2,
    );
    const after = withSnapshot(before, { balance: "1000000000000000", nonce: 0, height: 3, hash: "0x3" }, 3);
    expect(after).toMatchObject({
      last: { balance: "1000000000000000", nonce: 0, height: 3, hash: "0x3" },
      changes: before.changes,
    });
    expect(after.changes.map((change) => [change.height, change.delta])).toEqual([[12, "50"]]);
  });
});

describe("withChange", () => {
  it("puts the newest first and keeps a bounded list", () => {
    let changes: ReturnType<typeof withChange> = [];
    for (let height = 1; height <= MAX_CHANGES_KEPT + 5; height++) {
      changes = withChange(changes, {
        height,
        blockHash: "0x" + height.toString(16),
        heightBefore: height - 1,
        delta: "1",
        balance: String(height),
        nonceBefore: 0,
        nonceAfter: 0,
        seenAt: height,
      });
    }
    expect(changes).toHaveLength(MAX_CHANGES_KEPT);
    expect(changes[0]?.height).toBe(MAX_CHANGES_KEPT + 5);
    expect(changes.at(-1)?.height).toBe(6);
  });
});
