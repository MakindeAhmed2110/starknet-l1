// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { summarize } from "@/lib/chain";
import type { BlockInfo, BlockTx, Head } from "@/lib/nodeApi";

import { ChainPanel } from "./ChainPanel";

afterEach(cleanup);

const head: Head = { hash: "0x" + "22".repeat(32), height: 10, timestamp: 1_000, nextBasePrice: "1" };

/** Block 10 of the branch the head replaced: another hash at the head's height. */
const oldHeadBlock: BlockInfo = {
  hash: "0x" + "99".repeat(32),
  height: 10,
  parentHash: "0x" + "09".repeat(32),
  timestamp: 990,
  gas: 0,
  basePrice: "1",
  rewardAddress: "0x" + "00".repeat(31) + "01",
  txHashes: [],
  transactions: [],
  releases: [],
};

describe("ChainPanel", () => {
  it("does not show a replaced block as the head while the window is empty", () => {
    render(
      <ChainPanel
        head={head}
        now={1_000_000}
        summary={summarize([], undefined)}
        window={[]}
        held={new Map([[10, oldHeadBlock]])}
        targetSecs={10}
        blockGasLimit={undefined}
        selectedHeight={undefined}
        onSelect={() => {}}
        me={undefined}
        myHashes={new Set()}
      />,
    );
    expect(screen.getByText("Reading block 10…")).toBeDefined();
    expect(screen.queryByTitle(oldHeadBlock.hash)).toBeNull();
  });

  it("shows the metadata of a transaction that carries some, and none for one that carries none", () => {
    const payment = (hash: string): BlockTx => ({
      hash,
      sender: "0x" + "aa".repeat(32),
      nonce: 0,
      price: "2",
      priority: "1",
      action: "transfer",
      transfers: [{ recipient: "0x" + "bb".repeat(32), amount: "5" }],
    });
    const metadata = "0x" + "4a".repeat(32);
    // 32 zero bytes are metadata, not none.
    const zeros = "0x" + "00".repeat(32);
    const withMetadata: BlockTx = { ...payment("0x" + "c1".repeat(32)), metadata };
    const withZeros: BlockTx = { ...payment("0x" + "c2".repeat(32)), metadata: zeros };
    const without = payment("0x" + "c3".repeat(32));
    const missing = "0x" + "c4".repeat(32);
    const headBlock: BlockInfo = {
      ...oldHeadBlock,
      hash: head.hash,
      txHashes: [withMetadata.hash, missing, withZeros.hash, without.hash],
      transactions: [withMetadata, null, withZeros, without],
    };
    render(
      <ChainPanel
        head={head}
        now={1_000_000}
        summary={summarize([headBlock], undefined)}
        window={[headBlock]}
        held={new Map([[10, headBlock]])}
        targetSecs={10}
        blockGasLimit={undefined}
        selectedHeight={undefined}
        onSelect={() => {}}
        me={undefined}
        myHashes={new Set()}
      />,
    );
    expect(screen.getByText(/Incomplete block data/)).toBeDefined();
    expect(screen.getByText("Body unavailable")).toBeDefined();
    expect(screen.getByTitle(missing)).toBeDefined();
    expect(screen.getAllByText("Metadata")).toHaveLength(2);
    expect(screen.getAllByRole("button", { name: "Copy metadata" })).toHaveLength(2);
    expect(screen.getByTitle(metadata)).toBeDefined();
    expect(screen.getByTitle(zeros)).toBeDefined();
  });
});
