/** The accounts a wallet acts for, and the keys behind them. */

import type { PolicyView, KeySlot } from "./signer/protocol";

/** Which key signs: a devnet's funded account, or a seed this browser drew. */
export type KeyRef =
  | {
      kind: "funded";
      network: number;
      schemes: readonly string[];
      index: number;
    }
  | { kind: "seed"; scheme: string; seed: string };

/**
 * A single-key account whose seed stays in this browser. For devnet use only.
 */
export interface OwnAccount {
  label: string;
  scheme: string;
  /** The key's seed, 0x hex of the scheme's seed length. */
  seed: string;
  /** The address the seed gives. */
  address: string;
  /** When it was made, in milliseconds since the Unix epoch. */
  createdAt: number;
}

/**
 * The accounts in `stored` and in `held`, each once, oldest first. A tab writes its accounts
 * through this, so one that loaded before another tab made an account never erases it: an
 * account's seed may have no other copy. An account is its key, so two entries of one seed are
 * one account, and the held one is kept.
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
 * `entries` with `address` watched, added by `index` when that is set. An address already
 * watched stays one entry; an index given for it is kept on it, so that the entry is shown
 * under that index, but one it already carries is not replaced. When that changes nothing, it is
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
  setup?: PolicyView;
  keySlot: KeySlot;
}

/** An account's guardian: its address, and the key the wallet co-signs with, when it has it. */
export interface Guardian {
  address: string;
  label: string;
  /** `undefined` when the wallet cannot derive the guardian's key: it then cannot co-sign. */
  key: KeyRef | undefined;
}

/** The funded key depends only on the network, enabled schemes and account index. */
export function fundedKeyRef(network: number, schemes: readonly string[], index: number): KeyRef {
  return { kind: "funded", network, schemes, index };
}

/** The map key of a key in the signer worker. */
export function keyName(ref: KeyRef): string {
  return ref.kind === "funded"
    ? `funded/${ref.network}/${ref.schemes.join(",")}/${ref.index}`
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
