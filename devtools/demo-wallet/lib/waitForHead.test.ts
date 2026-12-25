import { describe, expect, it } from "vitest";

import { waitForNewHead } from "./waitForHead";

/** A clock that only moves when the wait sleeps, and a head that changes after `changeAfterReads`. */
function fakeChain(changeAfterReads: number) {
  let reads = 0;
  let clock = 0;
  return {
    readHead: async () => {
      reads++;
      return { hash: reads > changeAfterReads ? "0xnew" : "0xold" };
    },
    sleep: async (ms: number) => {
      clock += ms;
    },
    now: () => clock,
    reads: () => reads,
  };
}

describe("waitForNewHead", () => {
  it("returns as soon as the head moves", async () => {
    const chain = fakeChain(3);
    await waitForNewHead(chain.readHead, "0xold", 60_000, 2_000, chain.sleep, chain.now);
    expect(chain.reads()).toBe(4);
    expect(chain.now()).toBe(6_000);
  });

  it("returns at once when the head already moved", async () => {
    const chain = fakeChain(0);
    await waitForNewHead(chain.readHead, "0xold", 60_000, 2_000, chain.sleep, chain.now);
    expect(chain.reads()).toBe(1);
  });

  it("fails at the deadline when no block comes", async () => {
    const chain = fakeChain(Number.POSITIVE_INFINITY);
    await expect(waitForNewHead(chain.readHead, "0xold", 10_000, 2_000, chain.sleep, chain.now)).rejects.toThrow(
      "no new block within 10 s",
    );
    expect(chain.now()).toBe(10_000);
  });
});
