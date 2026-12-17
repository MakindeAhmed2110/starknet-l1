/**
 * Balance tracking: each watched account's balance and nonce as read at successive heads, and
 * the changes between reads, each with the height of the head that showed it.
 */

/** An account as read at one head. */
export interface BalanceSnapshot {
  /** The balance in base units, a decimal string. */
  balance: string;
  nonce: number;
  /** The height of the head the read saw. */
  height: number;
  /** The hash of that head. */
  hash: string;
}

/** A change between two reads of one account. */
export interface BalanceChange {
  /** The height of the head that first showed the new balance. */
  height: number;
  /** That head's hash, which names the block at `height` the change came with. */
  blockHash: string;
  /**
   * The height of the read before it: the change holds the blocks after `heightBefore` up to
   * `height` (inclusive), more than one when reads skipped blocks. Equal to `height` when a
   * block replaced the head block at the same height; such a change holds no block the wallet can
   * name, and Activity shows it as a replaced block.
   */
  heightBefore: number;
  /** The new balance minus the old, a signed decimal string. */
  delta: string;
  /** The balance after the change. */
  balance: string;
  nonceBefore: number;
  nonceAfter: number;
  /** When the wallet saw it, in milliseconds since the Unix epoch. */
  seenAt: number;
}

/** How many changes the wallet keeps per account. */
export const MAX_CHANGES_KEPT = 50;

/**
 * The change from `previous` to `current`, seen at `seenAt`; `undefined` when nothing changed
 * or when there is no earlier read to compare with.
 */
export function balanceChange(
  previous: BalanceSnapshot | undefined,
  current: BalanceSnapshot,
  seenAt: number,
): BalanceChange | undefined {
  if (previous === undefined) {
    return undefined;
  }
  if (previous.balance === current.balance && previous.nonce === current.nonce) {
    return undefined;
  }
  return {
    height: current.height,
    blockHash: current.hash,
    heightBefore: previous.height,
    delta: (BigInt(current.balance) - BigInt(previous.balance)).toString(),
    balance: current.balance,
    nonceBefore: previous.nonce,
    nonceAfter: current.nonce,
    seenAt,
  };
}

/** What the wallet tracks of one account: its last read and the changes it saw. */
interface BalanceHistory {
  last: BalanceSnapshot | undefined;
  changes: BalanceChange[];
  /** Prior distinct heads, newest first, including reads where nothing changed. */
  history?: BalanceSnapshot[];
  /** End of a gap where the wallet could not compare balances across a fork. */
  incompleteThrough?: number;
}

/** One account's visible history and, during a partial fork read, its last known history. */
export interface TrackedBalance extends BalanceHistory {
  /** Retain one bounded copy until a later batch can identify the shared parent. */
  beforeFork?: BalanceHistory;
}

/**
 * Discard changes on the replaced branch. Only compare the next read against a balance
 * observed at a block known to both branches. The account read can beat fork detection,
 * so even the new branch's first change may still be measured from the old branch.
 */
export function rewindBalance(
  tracked: TrackedBalance,
  shared: ReadonlyMap<number, string>,
  headHeight: number,
): TrackedBalance {
  // A matching new head does not resolve the gap preceding it. Prefer an earlier
  // verified observation, or retain the evidence for another block read.
  const restored = beforeGap(tracked, shared);
  if (restored) return restored;
  const current = sharedBalance(tracked, shared);
  if (current) return { ...current, beforeFork: tracked.beforeFork };
  const { last, changes, history, incompleteThrough } = tracked;
  return {
    last: undefined,
    changes: [],
    incompleteThrough: headHeight,
    beforeFork: tracked.beforeFork ?? { last, changes, history, incompleteThrough },
  };
}

/** The most recent verifiable balance and its earlier changes, if any. */
function sharedBalance(tracked: BalanceHistory, shared: ReadonlyMap<number, string>): BalanceHistory | undefined {
  const history = tracked.history ?? [];
  const reads = tracked.last === undefined ? history : [tracked.last, ...history];
  const common = reads.filter((read) => shared.get(read.height) === read.hash);
  // A retained change also records an exact post-block balance, even if its snapshot
  // is no longer among the recent reads.
  const change = tracked.changes.find((row) => shared.get(row.height) === row.blockHash);
  const last = common[0] ?? (change && {
    height: change.height, hash: change.blockHash, balance: change.balance, nonce: change.nonceAfter,
  });
  if (last === undefined) return undefined;
  return {
    last,
    incompleteThrough: tracked.incompleteThrough,
    history: common.slice(1),
    changes: tracked.changes.filter((row) =>
      row.height < last.height || (row.height === last.height && row.blockHash === last.hash),
    ),
  };
}

/** The latest shared observation strictly before the first read following a gap. */
function beforeGap(tracked: TrackedBalance, chain: ReadonlyMap<number, string>): BalanceHistory | undefined {
  const { beforeFork, incompleteThrough } = tracked;
  if (!beforeFork || incompleteThrough === undefined) return undefined;
  return sharedBalance(beforeFork, new Map([...chain].filter(([height]) => height < incompleteThrough)));
}

/**
 * A later poll may fill the gap that hid the shared parent. Replay account reads
 * since then, preserving later credits and their times. Never use the first read
 * after the gap itself as proof of a pre-fork balance.
 */
export function recoverBalance(
  tracked: TrackedBalance,
  chain: ReadonlyMap<number, string>,
  seenAt: number,
): TrackedBalance {
  const { last, history } = tracked;
  const baseline = beforeGap(tracked, chain);
  if (!baseline) return tracked;
  if (!last) return baseline;
  const reads = [last, ...(history ?? [])].reverse();
  // A recovered credit belongs before any later activity already observed.
  const firstSeen = tracked.changes.at(-1)?.seenAt ?? seenAt;
  const headHeight = Math.max(...chain.keys());
  let restored = baseline;
  for (const read of reads) {
    // As in an ordinary poll, an account can be newer than the head we just read.
    // At or below the head, require its hash to match the recovered chain.
    if (read.height <= headHeight && chain.get(read.height) !== read.hash) return tracked;
    const change = tracked.changes.find((row) => row.blockHash === read.hash);
    restored = withSnapshot(restored, read, change?.seenAt ?? firstSeen);
  }
  return restored;
}

/**
 * `tracked` after a read `current` seen at `seenAt`. The wallet's reads never overlap, so the
 * latest read is the account as it is. A read at a lower head than the last one means the chain
 * went back, by a reorganization or a devnet that started over: the wallet takes the account as
 * it now is and records no change, since no block made one.
 */
export function withSnapshot(
  tracked: TrackedBalance | undefined,
  current: BalanceSnapshot,
  seenAt: number,
): TrackedBalance {
  const last = tracked?.last;
  const changes = tracked?.changes ?? [];
  const next: TrackedBalance = { ...tracked, last: current, changes };
  if (last === undefined) {
    if (next.incompleteThrough !== undefined) next.incompleteThrough = current.height;
    return next;
  }
  if (last.hash !== current.hash) {
    next.history = [last, ...(tracked?.history ?? [])].slice(0, MAX_CHANGES_KEPT);
    if (next.history.length === MAX_CHANGES_KEPT) delete next.beforeFork;
  }
  if (current.height >= last.height) {
    const change = balanceChange(last, current, seenAt);
    if (change !== undefined) next.changes = withChange(changes, change);
  }
  return next;
}

/** `changes` with `change` first, keeping at most [`MAX_CHANGES_KEPT`]. */
export function withChange(changes: BalanceChange[], change: BalanceChange): BalanceChange[] {
  return [change, ...changes].slice(0, MAX_CHANGES_KEPT);
}
