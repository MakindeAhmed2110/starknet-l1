/**
 * The cast: the accounts this browser holds for a network, written to a JSON file and read back,
 * so that a tester can carry them to another browser. For devnet use only: the file holds seeds.
 */

import type { OwnAccount, ReplacementKey } from "./accounts";
import { errorText } from "./errorText";

/** An account on the watch list, as the wallet stores it. */
export interface WatchedEntry {
  address: string;
  /** Its funded index, when it was added by one. */
  index: number | undefined;
}

/** What the file holds, in the form the wallet stores each part. */
export interface Cast {
  ownAccounts: OwnAccount[];
  watched: WatchedEntry[];
  replacementKeys: ReplacementKey[];
}

/** The most bytes a file to import may have: far above what a tester's cast takes. */
export const MAX_CAST_BYTES = 1_000_000;
/** The most entries a part of the file may have. */
export const MAX_CAST_ENTRIES = 1_000;

/** The cast as the text of its file. */
export function castJson(cast: Cast): string {
  return JSON.stringify(cast, null, 2);
}

/** The cast `text` holds; throws an `Error` that names what is wrong, for anything else. */
export function parseCast(text: string): Cast {
  if (new TextEncoder().encode(text).length > MAX_CAST_BYTES) throw new Error(`The file is over ${MAX_CAST_BYTES} bytes.`);
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw new Error("The file is not JSON.");
  }
  if (!isRecord(value)) throw new Error("The file is not an object.");
  return {
    ownAccounts: entries(value, "ownAccounts", ownAccount),
    watched: entries(value, "watched", watchedEntry),
    replacementKeys: entries(value, "replacementKeys", replacementKey),
  };
}

function entries<T>(cast: Record<string, unknown>, part: string, read: (entry: Record<string, unknown>) => T): T[] {
  const list = cast[part];
  if (!Array.isArray(list)) throw new Error(`${part} is not a list.`);
  if (list.length > MAX_CAST_ENTRIES) throw new Error(`${part} has over ${MAX_CAST_ENTRIES} entries.`);
  return list.map((entry, position) => {
    if (!isRecord(entry)) throw new Error(`${part}[${position}] is not an object.`);
    try {
      return read(entry);
    } catch (error) {
      throw new Error(`${part}[${position}]: ${errorText(error)}`);
    }
  });
}

function ownAccount(entry: Record<string, unknown>): OwnAccount {
  return {
    label: text(entry, "label"),
    scheme: text(entry, "scheme"),
    seed: hex(entry, "seed"),
    address: address(entry, "address"),
    createdAt: time(entry, "createdAt"),
  };
}

function watchedEntry(entry: Record<string, unknown>): WatchedEntry {
  const index = entry.index;
  if (index !== undefined && !(Number.isSafeInteger(index) && (index as number) >= 0)) {
    throw new Error("index is not a whole number.");
  }
  return { address: address(entry, "address"), index: index as number | undefined };
}

function replacementKey(entry: Record<string, unknown>): ReplacementKey {
  const key: ReplacementKey = {
    address: address(entry, "address"),
    scheme: text(entry, "scheme"),
    seed: hex(entry, "seed"),
    createdAt: time(entry, "createdAt"),
  };
  if (entry.refused === true) key.refused = true;
  else if (entry.refused !== undefined) throw new Error("refused is neither true nor absent.");
  return key;
}

function text(entry: Record<string, unknown>, field: string): string {
  const value = entry[field];
  if (typeof value !== "string" || value === "") throw new Error(`${field} is not a text.`);
  return value;
}

/** A seed as the wallet writes it: 0x and lowercase hex digits, two per byte. */
function hex(entry: Record<string, unknown>, field: string): string {
  const value = text(entry, field);
  if (!/^0x(?:[0-9a-f]{2})+$/.test(value)) throw new Error(`${field} is not 0x and lowercase hex.`);
  return value;
}

/** An address as the wallet writes it: 0x and 64 lowercase hex digits. */
function address(entry: Record<string, unknown>, field: string): string {
  const value = text(entry, field);
  if (!/^0x[0-9a-f]{64}$/.test(value)) throw new Error(`${field} is not 0x and 64 lowercase hex digits.`);
  return value;
}

/** Milliseconds since the Unix epoch. */
function time(entry: Record<string, unknown>, field: string): number {
  const value = entry[field];
  if (!Number.isSafeInteger(value) || (value as number) < 0) throw new Error(`${field} is not a time in milliseconds.`);
  return value as number;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
