import type { ReactNode } from "react";
import type { BlockHistory } from "./useBlockHistory";

export function HistoryRows({ history, forks, children }: {
  history: BlockHistory;
  forks?: boolean;
  children: ReactNode;
}) {
  const { newer, older, failed, loading } = history;
  return (
    <>
      {failed && (
        <button className="back-head history-more" onClick={history.retry}>
          {forks ? "Forks unavailable" : "History unavailable"} · Retry
        </button>
      )}
      {loading && !failed && !history.snapshot && <p className="hint fork-notice" role="status">Updating…</p>}
      <div className={forks ? "fork-scroll" : "block-scroll"} ref={history.scroller} onScroll={history.onScroll}
        role="region" aria-busy={loading && !failed} aria-label={forks ? "Fork history" : "Block history"} tabIndex={0}>
        {newer && <button className="back-head history-more" disabled={loading} onClick={newer}>Newer blocks</button>}
        {children}
        {older ? (
          <button className="back-head history-more" disabled={loading} onClick={older}>Older blocks</button>
        ) : history.current[0]?.height === 0 && (
          <p className="hint fork-notice">Genesis</p>
        )}
      </div>
    </>
  );
}
