// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { POLL_MS } from "@/lib/chain";
import { useBlockHistory } from "./useBlockHistory";
import type { ForkBlock, Forks, Head, NodeApi } from "@/lib/nodeApi";
import { ForkGraph } from "./ForkGraph";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const parent = { height: 0, hash: "genesis", parentHash: "zero" };
const a = { height: 1, hash: "aaaa", parentHash: parent.hash };
const b = { height: 1, hash: "bbbb", parentHash: parent.hash };
const head = { ...a, timestamp: 100, nextBasePrice: "1" };
const snapshot = { head, current: [parent, a], blocks: [b], truncated: false, olderHeight: null, newerHeight: null };

function Graph({ api, current, head, selected }: {
  api: Pick<NodeApi, "forks">;
  current: ForkBlock[];
  head: Head;
  selected?: string;
}) {
  const history = useBlockHistory(api, head, current, true);
  return <ForkGraph head={head} selected={selected} history={history} />;
}

it("links by hash, keeps the selected hash across a switch and discards late reads", async () => {
  const api = { forks: vi.fn<() => Promise<Forks>>().mockResolvedValue(snapshot) };
  const props = { api, head, current: [parent, a], selected: a.hash };
  const { rerender, container } = render(<Graph {...props} />);
  await screen.findByText("Shared parent");
  const selected = () => container.querySelector(".fork-node.selected");
  expect(selected()?.getAttribute("href")).toBe("#block/aaaa");
  expect(selected()?.classList.contains("other")).toBe(false);
  let resolveSlow!: (value: Forks) => void;
  api.forks.mockReturnValueOnce(new Promise(resolve => { resolveSlow = resolve; }));
  rerender(<Graph {...props} head={{ ...head, hash: "intermediate" }} />);
  expect(screen.getByText("Updating…")).toBeDefined();
  const next = { ...head, hash: b.hash };
  api.forks.mockResolvedValue({ ...snapshot, head: next, current: [parent, b], blocks: [a], truncated: true });
  rerender(<Graph {...props} head={next} current={[parent, b]} />);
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
  const { unmount } = render(<Graph api={{ forks }} head={head} current={[parent, a]} selected={undefined} />);
  const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
  await advance(0);
  expect(screen.getByText("No forks in view")).toBeDefined();
  expect(screen.getByText("#0")).toBeDefined();
  expect(screen.getByTitle("aaaa").getAttribute("href")).toBe("#block/aaaa");
  await advance(POLL_MS);
  expect(screen.getByText(/Forks unavailable/)).toBeDefined();
  expect(screen.queryByText("No forks in view")).toBeNull();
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
  const { container, rerender } = render(<Graph api={api} head={head} current={[parent, a]} selected={a.hash} />);
  const shown = () => container.querySelector(".fork-node.other")?.getAttribute("href");
  await screen.findByText("Branch 1 of 2");
  expect(shown()).toBe("#block/bbbb");
  fireEvent.click(screen.getByRole("button", { name: "Previous fork" }));
  expect(shown()).toBe("#block/cccc");
  rerender(<Graph api={api} head={head} current={[parent, a]} selected={parent.hash} />);
  expect(shown()).toBe("#block/cccc");
  rerender(<Graph api={api} head={head} current={[parent, a]} selected={b.hash} />);
  expect(shown()).toBe("#block/bbbb");
  expect(container.querySelector(".fork-node")?.getAttribute("href")).toBe("#block/aaaa");
});

it("jumps to an older fork across a gap, then follows the newer height", async () => {
  const chain = Array.from({ length: 101 }, (_, height) => ({ height, hash: "h" + height, parentHash: "h" + (height - 1) }));
  const latest = { ...head, height: 100, hash: "h100" };
  const recent = chain.slice(-20);
  const forks = vi.fn<NodeApi["forks"]>()
    .mockResolvedValueOnce({ ...snapshot, head: latest, current: recent, blocks: [], olderHeight: 20 })
    .mockResolvedValueOnce({
      ...snapshot, head: latest, current: chain.slice(6, 26), newerHeight: 74,
      blocks: [{ height: 20, hash: "other20", parentHash: "h19" }],
    })
    .mockResolvedValueOnce({
      ...snapshot, head: latest, current: chain.slice(60, 80), olderHeight: 20,
      blocks: [{ height: 74, hash: "other74", parentHash: "h73" }],
    });
  render(<Graph api={{ forks }} head={latest} current={recent} />);
  fireEvent.click(await screen.findByLabelText("Previous fork"));
  expect((await screen.findByTitle("other20")).getAttribute("href")).toBe("#block/other20");
  expect(forks).toHaveBeenLastCalledWith({ fromHeight: 6, toHeight: 25 });
  expect(screen.getByTitle("h6")).toBeDefined();
  fireEvent.click(screen.getByLabelText("Next fork"));
  await screen.findByTitle("other74");
  expect(forks).toHaveBeenLastCalledWith({ fromHeight: 60, toHeight: 79 });
  expect(screen.queryByTitle("other20")).toBeNull();
});

it("keeps the historical chain and its branches together while the wallet catches up", async () => {
  vi.useFakeTimers();
  const live = { ...head, height: 30, hash: "live" };
  const next = { ...live, height: 31, hash: "next" };
  const ahead = { ...live, height: 32, hash: "ahead" };
  const history = { ...snapshot, head: live };
  const refreshed = { ...snapshot, head: ahead, current: [parent, b], blocks: [a] };
  const forks = vi.fn<NodeApi["forks"]>()
    .mockResolvedValueOnce({ ...snapshot, head: live, current: [live], blocks: [], olderHeight: 1 })
    .mockResolvedValueOnce(history)
    .mockResolvedValue(refreshed);
  const api = { forks };
  const panel = (head: Head) => <Graph api={api} head={head} current={[{ ...a, ...head }]} />;
  const { rerender } = render(panel(live));
  const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
  await advance(0);
  fireEvent.click(screen.getByLabelText("Previous fork"));
  await advance(0);
  const expectHistory = () => {
    expect(screen.getByTitle(a.hash).classList.contains("other")).toBe(false);
    expect(screen.getByTitle(b.hash).classList.contains("other")).toBe(true);
  };
  expectHistory();
  await advance(POLL_MS);
  expectHistory();
  const list = screen.getByRole("region", { name: "Fork history" });
  const row = list.querySelector<HTMLElement>('[data-height="1"]')!;
  vi.spyOn(row, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, -list.scrollTop, 200, 60));
  fireEvent.scroll(list, { target: { scrollTop: 10 } });
  rerender(panel(next));
  fireEvent.scroll(list, { target: { scrollTop: 25 } });
  expectHistory();
  await advance(0);
  expectHistory();
  expect(screen.queryByTitle(next.hash)).toBeNull();
  rerender(panel(ahead));
  await advance(0);
  expect(list.scrollTop).toBe(25);
  expect(screen.getByTitle(a.hash).classList.contains("other")).toBe(true);
  expect(screen.getByTitle(b.hash).classList.contains("other")).toBe(false);
});
