"use client";

import { useLayoutEffect, useRef, useState } from "react";
import type { ForkBlock, Head } from "@/lib/nodeApi";
import { ExplorerLink } from "./ExplorerLink";
import { HistoryRows } from "./HistoryRows";
import { MiniButton } from "./Icons";
import type { BlockHistory } from "./useBlockHistory";

interface Props {
  history: BlockHistory;
  head: Head | undefined;
  selected: string | undefined;
}

export function ForkGraph({ history, head, selected }: Props) {
  const { snapshot, current, scroller } = history;
  const [branch, setBranch] = useState<{ end: string | number; selected?: string }>();
  const initial = useRef(true);
  const target = useRef<string | undefined>(undefined);
  const paths = history.paths;
  const selectedSide = snapshot?.blocks.find(block => block.hash === selected)?.hash;
  const preferred = branch && (!selectedSide || branch.selected === selectedSide) ? branch.end : selectedSide;
  const index = Math.max(0, paths.findIndex(path => path.some(block =>
    typeof preferred === "number" ? block.height === preferred : block.hash === preferred)));
  const active = paths[index];

  // Reveal the first fork when opening the graph, then respect manual scrolling.
  useLayoutEffect(() => {
    if (!snapshot || history.loading) return;
    const list = scroller.current;
    if (!list) return;
    const hash = target.current ?? (initial.current && !history.range ? active?.[0]?.hash : undefined);
    initial.current = false;
    target.current = undefined;
    if (!hash) return;
    const row = Array.from(list.querySelectorAll<HTMLElement>(".fork-node.other")).find(node => node.title === hash);
    if (row) list.scrollTop += row.getBoundingClientRect().top - list.getBoundingClientRect().top - list.clientHeight / 3;
  }, [snapshot, history.loading, history.range, active, scroller]);

  function choose(at: number, outside: number | null | undefined) {
    const end = paths[at]?.[0];
    if (end) {
      target.current = end.hash;
      setBranch({ end: end.hash, selected });
    } else if (outside != null) {
      setBranch({ end: outside, selected });
      history.jump(outside);
    }
  }

  const older = snapshot?.olderHeight;
  const newer = snapshot?.newerHeight;
  // Show independent forks together. When branches overlap, the picker decides
  // which path occupies the second lane.
  const side = new Map<number, ForkBlock>();
  for (const path of active ? [active, ...paths] : paths) {
    if (!path.some(block => side.has(block.height))) {
      for (const block of path) side.set(block.height, block);
    }
  }
  const main = new Map(current.map(block => [block.height, block.hash]));
  const first = current[0];
  if (first && first.height > 0 && side.get(first.height)?.parentHash === first.parentHash) {
    main.set(first.height - 1, first.parentHash);
  }
  const heights = [...new Set([...main.keys(), ...side.keys()])].sort((a, b) => b - a);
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
    <div className="fork-graph">
      {snapshot && !history.failed && (
        <div className="fork-picker">
          <MiniButton name="left" label="Previous fork" disabled={history.loading || (index + 1 >= paths.length && older == null)}
            onClick={() => choose(index + 1, older)} />
          <span className="hint" aria-live="polite">
            {history.loading ? "Updating…" : paths.length ? `Branch ${index + 1} of ${paths.length}` : "No forks in view"}
          </span>
          <MiniButton name="right" label="Next fork" disabled={history.loading || (index === 0 && newer == null)}
            onClick={() => choose(index - 1, newer)} />
        </div>
      )}
      {snapshot?.truncated && <p className="hint fork-notice" role="status">Partial view</p>}
      <div className="fork-row fork-labels"><span>Height</span><span>Current</span><span>Other branch</span></div>
      <HistoryRows history={history} forks>
        {heights.map(height => {
          const child = side.get(height + 1);
          const joined = child && child.parentHash === main.get(height);
          const linked = child && child.parentHash === side.get(height)?.hash;
          const other = side.get(height);
          return (
            <div className="fork-row" key={height} data-height={height}>
              <div className="num">#{height}{height === head?.height && main.get(height) === head.hash && <small>Head</small>}</div>
              <div className="fork-lanes">
                {main.has(height + 1) && main.has(height) && <i className="fork-line" />}
                {(linked || joined) && <i className={"fork-line other" + (joined ? " join" : "")} />}
                {node(main.get(height))}
                {joined && !other ? <span className="hint">Shared parent</span> : node(other?.hash, true)}
              </div>
            </div>
          );
        })}
        {first && side.has(first.height) && !main.has(first.height - 1) &&
          <p className="hint fork-notice">Starts before this view</p>}
      </HistoryRows>
    </div>
  );
}
