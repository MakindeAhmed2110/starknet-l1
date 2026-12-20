"use client";

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { CHAIN_WINDOW, POLL_MS } from "@/lib/chain";
import { forkPaths } from "@/lib/forks";
import type { ForkBlock, Forks, Head, NodeApi } from "@/lib/nodeApi";
import { ExplorerLink } from "./ExplorerLink";
import { MiniButton } from "./Icons";

interface Props {
  api: Pick<NodeApi, "forks">;
  head: Head | undefined;
  current: ForkBlock[];
  selected: string | undefined;
}

export function ForkGraph({ api, head, current, selected }: Props) {
  const [snapshot, setSnapshot] = useState<Forks | null>();
  const [branch, setBranch] = useState<{ end: string; selected?: string }>();
  const headHash = head?.hash;

  // Side blocks may arrive or fail validation while the current head stays put.
  useEffect(() => {
    setSnapshot(undefined);
    if (!headHash) return;
    let live = true;
    let reading = false;
    async function refresh() {
      if (reading || document.hidden) return;
      reading = true;
      try {
        const result = await api.forks();
        if (live) setSnapshot(result);
      } catch {
        if (live) setSnapshot(null);
      } finally {
        reading = false;
      }
    }
    void refresh();
    const timer = setInterval(refresh, POLL_MS);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      live = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [api, headHash]);

  const notice = (text: string) => <p role="status" className="hint fork-notice">{text}</p>;
  if (snapshot === null) return notice("Forks unavailable");
  const oldest = current[0];
  if (!snapshot || !head || !oldest || current.at(-1)?.hash !== head.hash ||
      current.length !== Math.min(head.height + 1, CHAIN_WINDOW) ||
      snapshot.head.hash !== head.hash || snapshot.head.height !== head.height) {
    return notice("Updating…");
  }
  let paths: ForkBlock[][];
  try {
    paths = forkPaths(snapshot.blocks, current);
  } catch {
    return notice("Forks unavailable");
  }
  if (!paths.length) return notice("No competing blocks in this view");
  // Stay on the chosen branch as more blocks extend it.
  const selectedSide = snapshot.blocks.find(block => block.hash === selected)?.hash;
  const preferred = branch && branch.selected === selectedSide ? branch.end : selectedSide;
  const index = Math.max(0, paths.findIndex(path => path.some(block => block.hash === preferred)));
  const choose = (at: number) => setBranch({ end: paths[at]![0]!.hash, selected: selectedSide });
  return (
    <div className="fork-graph">
      {paths.length > 1 && (
        <div className="fork-picker">
          <MiniButton name="left" label="Previous branch" disabled={index === 0} onClick={() => choose(index - 1)} />
          <span className="hint" aria-live="polite">Branch {index + 1} of {paths.length}</span>
          <MiniButton name="right" label="Next branch" disabled={index === paths.length - 1} onClick={() => choose(index + 1)} />
        </div>
      )}
      {snapshot.truncated && notice("Partial view")}
      <div className="fork-row fork-labels"><span>Height</span><span>Current</span><span>Other branch</span></div>
      <ForkRows path={paths[index]!} current={current} selected={selected} />
    </div>
  );
}

function ForkRows({ path, current, selected }: Pick<Props, "current" | "selected"> & { path: ForkBlock[] }) {
  const scroller = useRef<HTMLDivElement>(null);
  const head = current.at(-1)!;
  const oldest = current[0]!;
  const end = path[0]!;
  // A short fork can be many rows below the head. Reveal it on first display
  // or branch change without resetting manual scroll on every refresh.
  useLayoutEffect(() => {
    const list = scroller.current;
    const focus = list?.querySelector<HTMLElement>(".fork-node.other.selected") ??
      list?.querySelector<HTMLElement>(".fork-node.other");
    if (list && focus) {
      const offset = focus.getBoundingClientRect().top - list.getBoundingClientRect().top;
      list.scrollTop += offset - list.clientHeight / 3;
    }
  }, [end.hash, selected]);

  const first = path.at(-1)!;
  const shared = current.find(block => block.hash === first.parentHash) ??
    (oldest.parentHash === first.parentHash ? { height: oldest.height - 1, hash: first.parentHash } : undefined);
  const side = new Map(path.map(block => [block.height, block]));
  const main = new Map(current.map(block => [block.height, block.hash]));
  if (shared) main.set(shared.height, shared.hash);
  const heights = [...new Set([...main.keys(), ...side.keys()])]
    .filter(height => !shared || height >= shared.height).sort((a, b) => b - a);

  function node(hash: string | undefined, other = false) {
    if (!hash) return <span />;
    return (
      <ExplorerLink kind="block" value={hash}
        className={"fork-node mono" + (other ? " other" : "") + (selected === hash ? " selected" : "")}>
        <span className="visually-hidden">{other ? "Other branch" : "Current chain"} block </span>
        <span className="fork-prefix">{hash.slice(0, 6)}</span>…{hash.slice(-4)}
      </ExplorerLink>
    );
  }

  return (
    <div className="fork-scroll" ref={scroller}>
      {heights.map(height => {
        const joined = height === shared?.height;
        return (
          <div className="fork-row" key={height}>
            <div className="num">#{height}{height === head.height && <small>Head</small>}</div>
            <div className="fork-lanes">
              {main.has(height + 1) && main.has(height) && <i className="fork-line" />}
              {side.has(height + 1) && <i className={"fork-line other" + (joined ? " join" : "")} />}
              {node(main.get(height))}
              {joined ? <span className="hint">Shared parent</span> : node(side.get(height)?.hash, true)}
            </div>
          </div>
        );
      })}
      {!shared && <p className="hint fork-notice">Starts before this view</p>}
    </div>
  );
}
