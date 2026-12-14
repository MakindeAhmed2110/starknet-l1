/** The accounts a wallet acts for, and the keys behind them. */

import type { TransferDelays } from "./nodeApi";

/** Which key signs: a devnet's funded account, or a seed this browser drew. */
export type KeyRef =
  | {
      kind: "funded";
      network: number;
      scheme: string;
      index: number;
      /**
       * The network's block interval, in seconds: a funded account of index 3 modulo 4 waits ten
       * of them, held within the transfer delays, which its declaration, and so its address,
       * holds.
       */
      blockIntervalSecs: number;
      /** The network's shortest transfer delay, which an account of index 1 modulo 4 waits. */
      minTransferDelaySecs: number;
      maxTransferDelaySecs: number;
    }
  | { kind: "seed"; scheme: string; seed: string };

/**
 * An account made in this browser: a single-key account of its key, under the signer's fixed
 * salt. Its seed stays in this browser's storage: devnet only.
 */
export interface OwnAccount {
  label: string;
  scheme: string;
  /** The key's seed, 0x hex of the scheme's seed length. */
  seed: string;
  /**
   * The account's address, as the signer derived it from the seed when this was stored: the
   * address of its declaration. See `staleAddresses`.
   */
  address: string;
  /** When it was made, in milliseconds since the Unix epoch. */
  createdAt: number;
}

/**
 * The accounts in `stored` and in `held`, each once, oldest first. A tab writes its accounts
 * through this, so one that loaded before another tab made an account never erases it: an
 * account's seed may have no other copy. An account is its key, so two entries of one seed are
 * one account, and the held one is kept: its address is the one derived last.
 */
export function mergeOwnAccounts(stored: OwnAccount[], held: OwnAccount[]): OwnAccount[] {
  const bySeed = new Map<string, OwnAccount>();
  for (const account of [...stored, ...held]) {
    bySeed.set(`${account.scheme}/${account.seed}`, account);
  }
  return [...bySeed.values()].sort(
    (first, second) => first.createdAt - second.createdAt || first.address.localeCompare(second.address),
  );
}

/**
 * The stored addresses of `accounts` that are not what `addressOf` derives from the account's
 * seed now, each with the derived one. A wallet that signed the earlier transaction format
 * stored each account under its key's own address; the account design's address is its
 * declaration's.
 */
export async function staleAddresses(
  accounts: readonly OwnAccount[],
  addressOf: (account: OwnAccount) => Promise<string>,
): Promise<Map<string, string>> {
  const derived = new Map<string, string>();
  for (const account of accounts) {
    const address = await addressOf(account);
    if (address !== account.address) derived.set(account.address, address);
  }
  return derived;
}

/**
 * The funded indexes among `entries` whose stored address is not what `addressOf` derives for
 * the index now, each with the derived address. A watch entry added by index keeps the address
 * of the derivation it was added under; when the derivation changes, as it did when funded
 * accounts gained declarations and odd ones a guardian, the index names another address. An
 * entry added by address names that address, whatever derives it, and is left out, and so is an
 * index whose derivation fails (such as one whose address needs a block interval the node does
 * not report): it keeps its address, and the others move all the same.
 */
export async function staleWatched(
  entries: readonly { address: string; index: number | undefined }[],
  addressOf: (index: number) => Promise<string>,
): Promise<Map<number, string>> {
  const derived = new Map<number, string>();
  for (const entry of entries) {
    if (entry.index === undefined || derived.has(entry.index)) continue;
    let address: string;
    try {
      address = await addressOf(entry.index);
    } catch {
      continue;
    }
    if (address !== entry.address) derived.set(entry.index, address);
  }
  return derived;
}

/**
 * `entries` with each one added by an index in `derived` at its derived address. Where two end
 * up at one address, one is kept: the one that carries an index, so that it keeps following its
 * index, else the first.
 */
export function movedWatched<Entry extends { address: string; index: number | undefined }>(
  entries: readonly Entry[],
  derived: ReadonlyMap<number, string>,
): Entry[] {
  const moved = entries.map((entry) =>
    entry.index === undefined ? entry : { ...entry, address: derived.get(entry.index) ?? entry.address },
  );
  const kept = new Map<string, Entry>();
  for (const entry of moved) {
    const held = kept.get(entry.address);
    if (held === undefined || (held.index === undefined && entry.index !== undefined)) {
      kept.set(entry.address, entry);
    }
  }
  // In the order of the entries kept.
  return moved.filter((entry) => kept.get(entry.address) === entry);
}

/**
 * `entries` with `address` watched, added by `index` when that is set. An address already
 * watched stays one entry; an index given for it is kept on it, so that it follows the index
 * from then on, but one it already carries is not replaced. When that changes nothing, it is
 * `entries` itself, so that React keeps the list it has.
 */
export function withWatched<Entry extends { address: string; index: number | undefined }>(
  entries: Entry[],
  entry: Entry,
): Entry[] {
  const held = entries.find((each) => each.address === entry.address);
  if (held === undefined) return [...entries, entry];
  if (held.index !== undefined || entry.index === undefined) return entries;
  return entries.map((each) => (each === held ? { ...held, index: entry.index } : each));
}

/** Which account the wallet acts as. */
export type AccountChoice = { kind: "own"; address: string } | { kind: "funded"; index: number };

/** The account the wallet acts as, with what signs for it. */
export interface ActiveAccount {
  label: string;
  /** One to three characters for the avatar. */
  badge: string;
  address: string;
  key: KeyRef;
  /** Its guardian, which co-signs its transfers; `undefined` for an account with none. */
  guardian?: Guardian;
}

/** An account's guardian: its address, and the key the wallet co-signs with, when it has it. */
export interface Guardian {
  address: string;
  label: string;
  /** `undefined` when the wallet cannot derive the guardian's key: it then cannot co-sign. */
  key: KeyRef | undefined;
}

/**
 * The transfer delays of a devnet whose node reports none, built before it did: 2 seconds to 7
 * days. A node that reports them is taken at its word.
 */
export const UNREPORTED_TRANSFER_DELAYS: TransferDelays = { minSecs: 2, maxSecs: 604_800 };

/**
 * The key of funded account `index` of network `network` under `scheme`, on a network whose
 * blocks come every `blockIntervalSecs` seconds and whose transfer delays are `transferDelays`,
 * as the node reports them. An account of odd index waits the shortest delay, or at index 3
 * modulo 4 ten block intervals within the delays, so its address depends on them; one of even
 * index waits nothing, and a node that reports none of them is no obstacle. Delays the node does
 * not report are {@link UNREPORTED_TRANSFER_DELAYS}.
 *
 * @throws for an account of index 3 modulo 4 when the interval is unknown: its address cannot be
 *   derived.
 */
export function fundedKeyRef(
  network: number,
  scheme: string,
  index: number,
  blockIntervalSecs: number | undefined,
  transferDelays: TransferDelays | undefined,
): KeyRef {
  if (blockIntervalSecs === undefined && index % 4 === 3) {
    throw new Error(`the node reports no block interval, which account ${index}'s address depends on`);
  }
  const delays = transferDelays ?? UNREPORTED_TRANSFER_DELAYS;
  return {
    kind: "funded",
    network,
    scheme,
    index,
    blockIntervalSecs: blockIntervalSecs ?? 0,
    minTransferDelaySecs: delays.minSecs,
    maxTransferDelaySecs: delays.maxSecs,
  };
}

/** The map key of a key in the signer worker. */
export function keyName(ref: KeyRef): string {
  return ref.kind === "funded"
    ? `funded/${ref.network}/${ref.scheme}/${ref.blockIntervalSecs}/${ref.minTransferDelaySecs}/${ref.maxTransferDelaySecs}/${ref.index}`
    : `seed/${ref.scheme}/${ref.seed}`;
}

/**
 * `numBytes` random bytes as 0x hex, from the browser's cryptographic generator. `fill` is the
 * generator; tests pass their own.
 */
export function randomSeedHex(
  numBytes: number,
  fill: (bytes: Uint8Array) => Uint8Array = (bytes) => crypto.getRandomValues(bytes),
): string {
  const bytes = fill(new Uint8Array(numBytes));
  return `0x${Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

/** The label of the next account made in this browser: My account 1, then 2, and so on. */
export function nextOwnLabel(accounts: OwnAccount[]): string {
  const taken = new Set(accounts.map((account) => account.label));
  let number = accounts.length + 1;
  while (taken.has(`My account ${number}`)) {
    number++;
  }
  return `My account ${number}`;
}
