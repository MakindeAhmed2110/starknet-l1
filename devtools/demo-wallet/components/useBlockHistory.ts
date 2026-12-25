import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { forkPaths } from "@/lib/forks";
import { CHAIN_WINDOW, POLL_MS } from "@/lib/chain";
import type { BlockInfo, ForkBlock, ForkRange, Forks, Head, NodeApi } from "@/lib/nodeApi";

// Keep overlapping windows so scrolling costs bounded memory even on a long chain.
const WINDOW_SIZE = 4 * CHAIN_WINDOW;
const EDGE_PX = 100;

export function useBlockHistory(
  api: Pick<NodeApi, "forks">,
  head: Head | undefined,
  liveBlocks: ForkBlock[],
  showForks: boolean,
) {
  const [range, setRange] = useState<ForkRange>();
  const [page, setPage] = useState<{ range?: ForkRange; result: Forks; paths: ForkBlock[][] }>();
  const [failed, setFailed] = useState(false);
  const [retry, setRetry] = useState(0);
  const scroller = useRef<HTMLDivElement>(null);
  const focus = useRef<number | "latest" | undefined>(undefined);
  const headHash = head?.hash;
  const height = head?.height;
  const needsRead = showForks || !!range;

  useEffect(() => {
    setFailed(false);
    if (!headHash || height === undefined || !needsRead) {
      setPage(undefined);
      return;
    }
    if (range && range.fromHeight > height) {
      setRange(undefined);
      return;
    }
    let live = true;
    let reading = false;
    async function refresh() {
      if (reading || document.hidden) return;
      reading = true;
      try {
        const result = await api.forks(range);
        if (!live) return;
        setFailed(false);
        if (result.head.hash === headHash && result.head.height === height) {
          setPage({ range, result, paths: forkPaths(result.blocks, result.current) });
        } else if (!range) {
          setPage(undefined);
        }
      } catch {
        if (live) setFailed(true);
      } finally {
        reading = false;
      }
    }
    void refresh();
    // Side blocks can change even when the head stays put.
    const timer = setInterval(refresh, POLL_MS);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      live = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [api, headHash, height, range, needsRead, retry]);

  const matching = needsRead && page && page.result.head.hash === headHash &&
    page.result.head.height === height ? page : undefined;
  const loading = needsRead && (!matching || matching.range !== range);
  // The wallet and history poll independently. Keep both lanes of the last
  // verified historical page in place until the new head agrees with the wallet.
  const visible = matching ?? (range && page?.range ? page : undefined);
  const current = visible?.result.current ?? liveBlocks;
  const first = current[0]?.height;
  const last = current.at(-1)?.height;
  const canLoadOlder = first !== undefined && first > 0;
  const canLoadNewer = last !== undefined && height !== undefined && last < height;
  const anchor = useRef<{ height: string; offset: number } | undefined>(undefined);

  function load(older: boolean) {
    if (loading || first === undefined || last === undefined || height === undefined) return;
    const fromHeight = older ? Math.max(0, first - CHAIN_WINDOW) : first;
    const toHeight = older ? last : Math.min(height, last + CHAIN_WINDOW);
    if (fromHeight === first && toHeight === last) return;
    setRange(older
      ? { fromHeight, toHeight: Math.min(last, fromHeight + WINDOW_SIZE - 1) }
      : { fromHeight: Math.max(first, toHeight - WINDOW_SIZE + 1), toHeight });
  }

  function jump(target: number) {
    if (height === undefined) return;
    focus.current = target;
    if (target > height) {
      setRange(undefined);
    } else {
      const toHeight = Math.min(height, target + 5);
      setRange({ fromHeight: Math.max(0, toHeight - CHAIN_WINDOW + 1), toHeight });
    }
  }

  function latest() {
    focus.current = range ? "latest" : undefined;
    anchor.current = undefined;
    if (range) {
      // Scroll only once the live rows replace the old range. Otherwise the
      // scroll event at the top can fetch another page of historical blocks.
      setRange(undefined);
      setPage(undefined);
    } else if (scroller.current) {
      scroller.current.scrollTop = 0;
    }
  }

  // Preserve the first visible row as the window slides or the head advances.
  function onScroll() {
    const list = scroller.current;
    if (!list || focus.current === "latest") return;
    const top = list.getBoundingClientRect().top;
    const row = Array.from(list.querySelectorAll<HTMLElement>("[data-height]"))
      .find(element => element.getBoundingClientRect().bottom > top);
    anchor.current = row && (list.scrollTop > 0 || canLoadNewer)
      ? { height: row.dataset.height!, offset: row.getBoundingClientRect().top - top }
      : undefined;
    if (loading || failed || !list.clientHeight || list.scrollHeight <= list.clientHeight) return;
    if (list.scrollTop < EDGE_PX && canLoadNewer) load(false);
    else if (list.scrollHeight - list.scrollTop - list.clientHeight < EDGE_PX && canLoadOlder) load(true);
  }

  useLayoutEffect(() => {
    const list = scroller.current;
    if (!list || loading) return;
    const target = focus.current;
    focus.current = undefined;
    if (target === "latest") {
      list.scrollTop = 0;
    } else {
      const position = target === undefined ? anchor.current : { height: String(target), offset: list.clientHeight / 3 };
      if (!position) return;
      const row = list.querySelector<HTMLElement>('[data-height="' + position.height + '"]');
      if (row) list.scrollTop += row.getBoundingClientRect().top - list.getBoundingClientRect().top - position.offset;
    }
  }, [first, last, loading, showForks, matching?.result.blocks.at(-1)?.height]);

  return {
    snapshot: visible?.result, paths: visible?.paths ?? [], current, scroller,
    onScroll, latest, jump, loading, failed, range,
    retry: () => setRetry(count => count + 1),
    older: canLoadOlder ? () => load(true) : undefined,
    newer: canLoadNewer ? () => load(false) : undefined,
  };
}

export type BlockHistory = ReturnType<typeof useBlockHistory>;

/** Fill older list rows without fetching transaction bodies or changing the wallet's live window. */
export function useBlockRows(
  api: Pick<NodeApi, "blocks">,
  current: ForkBlock[],
  held: ReadonlyMap<number, BlockInfo>,
) {
  const [cache, setCache] = useState(() => new Map<string, BlockInfo>());
  const [attempted, setAttempted] = useState<ForkBlock[]>();
  const reading = useRef(false);
  const rows = useMemo(() => current.map(({ height, hash }) => {
    const live = held.get(height);
    const block = live?.hash === hash ? live : cache.get(hash);
    return { height, hash, block: block?.height === height ? block : undefined };
  }), [current, held, cache]);

  useEffect(() => {
    // Keep matching live rows before the wallet drops them on a head advance, even
    // while a batch is in flight. Only retain this page, without bodies or releases.
    const visible = new Map<string, BlockInfo>();
    const missing: number[] = [];
    let added = false;
    for (const { height, hash, block } of rows) {
      if (!block) {
        missing.push(height);
        continue;
      }
      const cached = cache.get(hash);
      if (!cached) added = true;
      visible.set(hash, cached ?? { ...block, transactions: undefined, releases: undefined });
    }
    if (added || visible.size !== cache.size) setCache(visible);

    // Serialize reads even if another page arrives first. A fresh snapshot retries missing rows.
    if (reading.current || attempted === current || !missing.length) return;
    reading.current = true;
    async function read() {
      try {
        const result = await api.blocks(missing, false);
        // A height lookup can cross a reorganization. Merge by hash so a late
        // answer cannot replace a different block at the same height.
        setCache(previous => {
          const next = new Map(previous);
          for (const { height, hash } of current) {
            const block = result.blocks.get(height);
            if (block?.hash === hash) next.set(hash, block);
          }
          return next;
        });
      } catch {
        // Keep the overlapping rows and retry the rest on the next history poll.
      }
      reading.current = false;
      setAttempted(current);
    }
    void read();
  }, [api, attempted, cache, current, rows]);

  return { rows, loading: attempted !== current };
}
