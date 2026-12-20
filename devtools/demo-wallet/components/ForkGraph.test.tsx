// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { POLL_MS } from "@/lib/chain";
import type { Forks } from "@/lib/nodeApi";
import { ForkGraph } from "./ForkGraph";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const parent = { height: 0, hash: "genesis", parentHash: "zero" };
const a = { height: 1, hash: "aaaa", parentHash: parent.hash };
const b = { height: 1, hash: "bbbb", parentHash: parent.hash };
const head = { ...a, timestamp: 100, nextBasePrice: "1" };
const snapshot = { head, blocks: [b], truncated: false };

it("links by hash, keeps the selected hash across a switch and discards late reads", async () => {
  const api = { forks: vi.fn<() => Promise<Forks>>().mockResolvedValue(snapshot) };
  const props = { api, head, current: [parent, a], selected: a.hash };
  const { rerender, container } = render(<ForkGraph {...props} />);
  await screen.findByText("Shared parent");
  const selected = () => container.querySelector(".fork-node.selected");
  expect(selected()?.getAttribute("href")).toBe("#block/aaaa");
  expect(selected()?.classList.contains("other")).toBe(false);
  let resolveSlow!: (value: Forks) => void;
  api.forks.mockReturnValueOnce(new Promise(resolve => { resolveSlow = resolve; }));
  rerender(<ForkGraph {...props} head={{ ...head, hash: "intermediate" }} />);
  expect(screen.getByText("Updating…")).toBeDefined();
  const next = { ...head, hash: b.hash };
  api.forks.mockResolvedValue({ head: next, blocks: [a], truncated: true });
  rerender(<ForkGraph {...props} head={next} current={[parent, b]} />);
  await screen.findByText("Partial view");
  await act(async () => resolveSlow(snapshot));
  expect(selected()?.getAttribute("href")).toBe("#block/aaaa");
  expect(selected()?.classList.contains("other")).toBe(true);
});

it("refreshes even at one head, distinguishes errors from empty results and stops on unmount", async () => {
  vi.useFakeTimers();
  const forks = vi.fn().mockResolvedValueOnce({ ...snapshot, blocks: [] })
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce({ ...snapshot, head: { ...head, hash: "stale" } })
    .mockResolvedValue(snapshot);
  const { unmount } = render(<ForkGraph api={{ forks }} head={head} current={[parent, a]} selected={undefined} />);
  const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
  await advance(0);
  expect(screen.getByText("No competing blocks in this view")).toBeDefined();
  await advance(POLL_MS);
  expect(screen.getByText("Forks unavailable")).toBeDefined();
  await advance(POLL_MS);
  expect(screen.getByText("Updating…")).toBeDefined();
  await advance(POLL_MS);
  expect(screen.getByText("Shared parent")).toBeDefined();
  unmount();
  await advance(POLL_MS);
  expect(forks).toHaveBeenCalledTimes(4);
});

it("chooses a different competing path without changing the current chain", async () => {
  const blocks = [b, { ...b, hash: "cccc" }];
  const api = { forks: async () => ({ ...snapshot, blocks }) };
  const { container, rerender } = render(<ForkGraph api={api} head={head} current={[parent, a]} selected={a.hash} />);
  const shown = () => container.querySelector(".fork-node.other")?.getAttribute("href");
  await screen.findByText("Branch 1 of 2");
  expect(shown()).toBe("#block/bbbb");
  fireEvent.click(screen.getByRole("button", { name: "Next branch" }));
  expect(shown()).toBe("#block/cccc");
  rerender(<ForkGraph api={api} head={head} current={[parent, a]} selected={parent.hash} />);
  expect(shown()).toBe("#block/cccc");
  rerender(<ForkGraph api={api} head={head} current={[parent, a]} selected={b.hash} />);
  expect(shown()).toBe("#block/bbbb");
  expect(container.querySelector(".fork-node")?.getAttribute("href")).toBe("#block/aaaa");
});
