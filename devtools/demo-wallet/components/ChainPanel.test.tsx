// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { summarize } from "@/lib/chain";
import type { BlockInfo, BlockTx, Head } from "@/lib/nodeApi";

import { ChainPanel } from "./ChainPanel";

afterEach(cleanup);

const controls = {
  api: { blockByHash: async () => undefined },
  health: "ok" as const, networkId: 1, unavailable: new Set<number>(), labelOf: String, onClose: () => {},
};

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
  it("looks up heights, the latest head and exact hashes without treating a fork as the head", async () => {
    const choose = vi.fn();
    const api = { blockByHash: vi.fn(async (hash: string) => hash === oldHeadBlock.hash ? oldHeadBlock : undefined) };
    const current = { ...oldHeadBlock, hash: head.hash };
    const props = {
      ...controls, api, head, now: 1_000_000, window: [current], summary: summarize([current], undefined),
      held: new Map([[10, current]]), targetSecs: 10, blockGasLimit: undefined, selectedHeight: undefined,
      onSelect: choose, me: undefined, myHashes: new Set<string>(),
    };
    const { rerender } = render(<ChainPanel {...props} />);
    const enter = (value: string) => {
      const input = screen.getByLabelText("Block number or hash");
      fireEvent.change(input, { target: { value } });
      fireEvent.keyDown(input, { key: "Enter" });
    };
    enter("11");
    expect(screen.getByRole("alert")).toBeTruthy();
    enter("0x12");
    expect(choose).not.toHaveBeenCalled();
    expect(api.blockByHash).not.toHaveBeenCalled();
    enter("#0");
    expect(choose).toHaveBeenLastCalledWith(0);
    enter("latest");
    expect(choose).toHaveBeenLastCalledWith(undefined);
    enter("0x" + "f1".repeat(32));
    await screen.findByText("No block found for this hash.");
    enter(oldHeadBlock.hash);
    await waitFor(() => expect(choose).toHaveBeenLastCalledWith(oldHeadBlock));
    rerender(<ChainPanel {...props} exact={oldHeadBlock} selectedHeight={10} />);
    expect(screen.getByText(/outside the current chain/)).toBeTruthy();
    expect(screen.queryByText("Latest")).toBeNull();
    fireEvent.click(screen.getByText("Block details"));
    expect(screen.getByTitle(oldHeadBlock.hash)).toBeTruthy();
    expect(props.held.get(10)?.hash).toBe(head.hash);
    fireEvent.click(screen.getByText("Go to latest"));
    expect(choose).toHaveBeenLastCalledWith(undefined);
  });

  it("checks a pinned hash against the new head even before its block loads", () => {
    const props = {
      ...controls, head, now: 1_000_000, summary: summarize([], undefined), window: [],
      held: new Map([[10, oldHeadBlock]]), targetSecs: 10, blockGasLimit: undefined,
      selectedHeight: 10, exact: oldHeadBlock, onSelect: () => {}, me: undefined, myHashes: new Set<string>(),
    };
    render(<ChainPanel {...props} />);
    expect(screen.getByText(/outside the current chain/)).toBeTruthy();
    fireEvent.click(screen.getByText("Block details"));
    expect(screen.getByText("Depth").nextElementSibling?.textContent).toBe("—");
  });

  it("waits for the head poll to catch up when a hash lookup finds a newer block", () => {
    const newer = { ...oldHeadBlock, height: 11, parentHash: head.hash };
    const current = { ...oldHeadBlock, hash: head.hash };
    // WalletApp omits the selected height while the pinned block is ahead of the poll.
    const props = {
      ...controls, head, now: 1_000_000, summary: summarize([current], undefined), window: [current],
      held: new Map([[10, current]]), targetSecs: 10, blockGasLimit: undefined,
      selectedHeight: undefined, exact: newer, onSelect: () => {}, me: undefined, myHashes: new Set<string>(),
    };
    const { rerender } = render(<ChainPanel {...props} />);
    fireEvent.click(screen.getByText("Block details"));
    expect(screen.getByText(/Cannot confirm/)).toBeTruthy();
    expect(screen.queryByText(/outside the current chain/)).toBeNull();
    expect(screen.getByText("Depth").nextElementSibling?.textContent).toBe("—");
    rerender(<ChainPanel {...props} exact={{ ...newer, releases: undefined }} />);
    expect(screen.getByText(/outside the current chain/)).toBeTruthy();
    rerender(<ChainPanel {...props} selectedHeight={11} head={{ ...head, height: 11, hash: newer.hash }} />);
    expect(screen.queryByText(/outside the current chain|Cannot confirm/)).toBeNull();
    expect(screen.getByText("Depth").nextElementSibling?.textContent).toBe("1");
  });

  it("withholds depth until a pinned hash below the window can be checked by height", () => {
    const props = {
      ...controls, head: { ...head, height: 50 }, now: 1_000_000, summary: summarize([], undefined), window: [],
      held: new Map<number, BlockInfo>(), targetSecs: 10, blockGasLimit: undefined,
      selectedHeight: 10, exact: oldHeadBlock, onSelect: () => {}, me: undefined, myHashes: new Set<string>(),
    };
    const { rerender } = render(<ChainPanel {...props} />);
    fireEvent.click(screen.getByText("Block details"));
    const depth = () => screen.getByText("Depth").nextElementSibling?.textContent;
    expect(screen.getByText(/Cannot confirm/)).toBeTruthy();
    expect(depth()).toBe("—");
    rerender(<ChainPanel {...props} held={new Map([[10, oldHeadBlock]])} />);
    expect(screen.queryByText(/Cannot confirm/)).toBeNull();
    expect(depth()).toBe("41");
    rerender(<ChainPanel {...props} held={new Map([[10, { ...oldHeadBlock, hash: head.hash }]])} />);
    expect(screen.getByText(/outside the current chain/)).toBeTruthy();
    expect(depth()).toBe("—");
    rerender(<ChainPanel {...props} exact={{ ...oldHeadBlock, releases: undefined }} />);
    expect(screen.getByText(/outside the current chain/)).toBeTruthy();
    expect(depth()).toBe("—");
  });

  it("preserves manual scrolling as the head advances and follows explicit selections", () => {
    const block = { ...oldHeadBlock, hash: head.hash };
    const next = { ...block, hash: "0x" + "33".repeat(32), height: 11, parentHash: block.hash };
    const panel = (latest: BlockInfo, selectedHeight?: number) => {
      const blocks = latest === block ? [block] : [block, latest];
      return <ChainPanel {...controls} head={{ ...head, height: latest.height, hash: latest.hash }}
        now={1_000_000} summary={summarize(blocks, undefined)} window={blocks}
        held={new Map(blocks.map(item => [item.height, item]))} targetSecs={10} blockGasLimit={undefined}
        selectedHeight={selectedHeight} onSelect={() => {}} me={undefined} myHashes={new Set<string>()} />;
    };
    const { rerender } = render(panel(block));
    const scroller = screen.getByRole("button", { name: /Block 10,/ }).parentElement!;
    scroller.scrollTop = 120;
    rerender(panel(next));
    expect(scroller.scrollTop).toBe(120);
    rerender(panel(block, 10));
    expect(scroller.scrollTop).toBe(0);
    scroller.scrollTop = 90;
    rerender(panel(next, 10));
    expect(scroller.scrollTop).toBe(90);
    rerender(panel(next));
    expect(scroller.scrollTop).toBe(0);
  });

  it("puts this wallet’s hashes first and pages through even missing bodies", () => {
    const hashes = Array.from({ length: 7 }, (_, n) => "0x" + n.toString().repeat(64));
    const block = { ...oldHeadBlock, hash: head.hash, txHashes: hashes, transactions: undefined };
    render(<ChainPanel {...controls} head={head} now={1_000_000} window={[block]} summary={summarize([block], undefined)}
      held={new Map([[10, block]])} targetSecs={10} blockGasLimit={undefined} selectedHeight={undefined}
      onSelect={() => {}} me="0xab" myHashes={new Set([hashes[6]!])} />);
    expect(screen.getByText("1–5 of 7")).toBeTruthy();
    expect(screen.getByTitle(hashes[6]!)).toBeTruthy();
    expect(screen.queryByTitle(hashes[5]!)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Next transactions" }));
    expect(screen.getByText("6–7 of 7")).toBeTruthy();
    fireEvent.click(screen.getByTitle(hashes[5]!));
    expect(screen.getByRole("button", { name: "Copy transaction hash" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Previous transactions" }));
    expect(screen.queryByText("Transaction hash")).toBeNull();
  });

  it("does not show a replaced block as the head while the window is empty", () => {
    render(
      <ChainPanel
        {...controls}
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
        {...controls}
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
    // Without an active account, a missing body has the same neutral icon as any other transfer.
    const icon = (hash: string) => screen.getByTitle(hash).closest("button")!.querySelector(".action-symbol svg");
    expect(icon(missing)?.isEqualNode(icon(without.hash))).toBe(true);
    for (const tx of [withMetadata, withZeros, without]) {
      fireEvent.click(screen.getByTitle(tx.hash));
      if (tx.metadata !== undefined) {
        expect(screen.getByRole("button", { name: "Copy metadata" })).toBeDefined();
        expect(screen.getByTitle(tx.metadata)).toBeDefined();
      } else {
        expect(screen.queryByText("Metadata")).toBeNull();
      }
    }
  });
});
