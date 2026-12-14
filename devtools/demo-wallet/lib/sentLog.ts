/**
 * The transactions this browser sent, kept across reloads. A refusal lives only here: the node
 * keeps no record of what it refused.
 */

import type { SubmitOutcome, TxStatus } from "./nodeApi";

/** One transfer of a sent transaction. */
export interface SentTransfer {
  to: string;
  /** In base units, a decimal string. */
  amount: string;
}

/** One transaction this browser sent. */
export interface SentTransaction {
  /**
   * A transaction from the person's account, paying one or more recipients; a mint: one
   * transfer from the faucet to them; a guardian setup, the owner-signed change at nonce 0 that
   * installs the account's guardian and delays; another change of the account's config; or a
   * watchtower's alert. The last three pay no one.
   */
  kind: "transfer" | "mint" | "setup" | "change" | "alert";
  /** The transaction's hash, 0x hex. */
  hash: string;
  /** The name of the account that sent it, as the wallet shows it. */
  fromLabel: string;
  from: string;
  /** The sender's nonce the transaction used. */
  nonce: number;
  /**
   * Its transfers in body order, 1 to `MAX_TRANSFERS`; a recipient may appear more than once.
   * None for a guardian setup, a config change or an alert.
   */
  transfers: SentTransfer[];
  /** The sum of the transfers' amounts, a decimal string. */
  amount: string;
  /** The gas the wallet computed for it. */
  gas: number;
  /** The most it could pay, a decimal string. */
  maxFee: string;
  /** When it was submitted, in milliseconds since the Unix epoch. */
  sentAt: number;
  /** How long the signature took, in milliseconds. */
  signingMs: number;
  /** The node's answer to the submission. */
  answer: SubmitOutcome;
  /**
   * The fault the wallet put in it on purpose, with its checks off (`lib/faults.ts`), as the
   * picker names it; absent for a transaction sent as built.
   */
  fault?: string | undefined;
  /**
   * Whether its transfers wait for their release, as the signer priced it: the block that
   * includes it takes the fee alone, and a later block the amounts. Absent: paid in its block.
   */
  waits?: boolean;
  /** What a config change sets, one line per field, as the wallet described it when it was sent. */
  change?: string[];
  /** The level an alert raises the watchtower's alert to. */
  alertLevel?: number;
  /** The guardian that co-signed it, as the wallet names it; absent for one the owner signed alone. */
  coSignedBy?: string | undefined;
  /** The latest status read; `undefined` until the first read. */
  status: TxStatus | undefined;
}

/** How many sent transactions the wallet keeps. */
export const MAX_SENT_KEPT = 100;

/**
 * Whether the wallet still asks the node about `sent`: accepted (or sent with its answer lost),
 * and neither in a block nor unknown to the node, or in a block with transfers that wait for
 * their release. A transaction the node no longer knows, after its pool dropped it or a devnet
 * started over, is closed: it no longer holds the account's next transaction back.
 */
export function isOpen(sent: SentTransaction): boolean {
  if (sent.answer.kind === "refused") {
    return false;
  }
  const status = sent.status;
  if (status?.kind === "included") {
    // A delayed transfer is read until its release or drop, and then until the height of the
    // block that did it is read, which Activity places its amounts by.
    const delayed = status.delayed;
    return delayed?.state === "waiting" || (delayed?.blockHash !== undefined && delayed.blockHeight === undefined);
  }
  return status?.kind !== "unknown";
}

/**
 * Whether `sent` holds its account's next transaction back: open, and not in a block. One in a
 * block whose transfers wait has used its nonce.
 */
export function holdsNonce(sent: SentTransaction): boolean {
  return isOpen(sent) && sent.status?.kind !== "included";
}

/** How much an answer says the node may hold the transaction: a refusal least. */
const ANSWER_RANK: Record<SubmitOutcome["kind"], number> = { refused: 0, unconfirmed: 1, accepted: 2 };

/**
 * One transaction sent twice, `older` then `newer`, as one entry. A transaction's hash covers
 * its body and not its signature, so the same transfer at the same nonce, sent again, has the
 * same hash. The entry takes the answer that says most that the node may hold it (accepted over
 * lost over refused), the newer of equals. When that is `newer`'s, so is the status, and an
 * entry the poll had closed (refused, unknown to the node) is asked about again; one `older`
 * read in a block keeps that status until `newer` has one. It keeps
 * `older`'s send time, when the transaction first went out.
 */
export function mergeSends(older: SentTransaction, newer: SentTransaction): SentTransaction {
  const newerWins = ANSWER_RANK[newer.answer.kind] >= ANSWER_RANK[older.answer.kind];
  const winner = newerWins ? newer : older;
  // The fault goes with the answer: a broken copy that was refused and a sound one the node took
  // share the body's hash.
  return {
    ...older,
    answer: winner.answer,
    // A copy sent again after the first was in a block has no status yet: the block's stays, so
    // the entry neither loses its height nor holds the account's nonce until the next poll.
    status: winner.status ?? (older.status?.kind === "included" ? older.status : undefined),
    fault: winner.fault,
    sentAt: Math.min(older.sentAt, newer.sentAt),
  };
}

/**
 * `log` with `sent` first, keeping at most [`MAX_SENT_KEPT`]. A transaction already in the log
 * (the same hash, sent again) stays one entry, where it was, merged by [`mergeSends`].
 */
export function withSent(log: SentTransaction[], sent: SentTransaction): SentTransaction[] {
  const index = log.findIndex((entry) => entry.hash === sent.hash);
  if (index === -1) {
    return [sent, ...log].slice(0, MAX_SENT_KEPT);
  }
  return log.map((entry, at) => (at === index ? mergeSends(entry, sent) : entry));
}

/**
 * The entries of `stored` and of `held`, one per transaction hash, newest first, keeping at most
 * [`MAX_SENT_KEPT`]. Where both hold the same entry, `held`'s wins: the tab's own poll keeps its
 * statuses. A tab writes its log through this, so one that loaded before another tab sent never
 * erases what that tab sent, and a log that holds one transaction twice, from before `withSent`
 * kept one entry per hash, holds it once again, merged by [`mergeSends`] in send-time order.
 */
export function mergeSentLogs(stored: SentTransaction[], held: SentTransaction[]): SentTransaction[] {
  const byKey = new Map<string, SentTransaction>();
  for (const sent of [...stored, ...held]) {
    const other = byKey.get(sent.hash);
    byKey.set(
      sent.hash,
      other === undefined ? sent : other.sentAt > sent.sentAt ? mergeSends(sent, other) : mergeSends(other, sent),
    );
  }
  return [...byKey.values()]
    .sort((first, second) => second.sentAt - first.sentAt || first.hash.localeCompare(second.hash))
    .slice(0, MAX_SENT_KEPT);
}

/** `log` with the statuses in `statuses` applied by hash. */
export function withStatuses(
  log: SentTransaction[],
  statuses: Map<string, TxStatus>,
): SentTransaction[] {
  return log.map((sent) => {
    const status = statuses.get(sent.hash);
    return status === undefined ? sent : { ...sent, status };
  });
}

/** The words the wallet shows for where `sent` is. */
export function describeSent(sent: SentTransaction): string {
  if (sent.answer.kind === "refused") {
    return `Refused: ${sent.answer.reason}`;
  }
  const status = sent.status;
  if (status === undefined) {
    if (sent.answer.kind === "unconfirmed") {
      return `Sent, but the node's answer was lost (${sent.answer.reason}). Asking for its status`;
    }
    // Until the first status read, where the node said it put the transaction.
    switch (sent.answer.where) {
      case "pool":
        return "In the pool, waiting for a block";
      case "waiting":
        return "Held by the node, not in the pool";
      case "included":
        return "In a block";
    }
  }
  if (status.kind === "pool") {
    return status.priceBelowBase
      ? "In the pool; its price is below the next base price, so it waits for the base price to fall"
      : "In the pool, waiting for a block";
  }
  switch (status.kind) {
    case "waiting":
      return "Held by the node, not in the pool";
    case "unknown":
      return "Not known to the node";
    case "included":
      return status.depth <= 1
        ? `In block ${status.height.toLocaleString("en-US")}`
        : `In block ${status.height.toLocaleString("en-US")}, ${status.depth} deep`;
  }
}

/** The status pill a sent transaction shows, by name. */
export type SentPill =
  | "Included"
  | "Pending"
  | "Waiting"
  | "Unconfirmed"
  | "Replaced"
  | "Unknown"
  | "Refused"
  | "Delayed"
  | "Released"
  | "Dropped";

/**
 * `seconds` since the Unix epoch as a time of day in UTC: "14:03:20 UTC". Past the range of a
 * `Date`, the seconds themselves: "9000000000000 s".
 */
export function utcTime(seconds: number): string {
  const date = new Date(seconds * 1000);
  // Past the range of a date, as a malformed status could give: the seconds themselves.
  if (Number.isNaN(date.getTime())) return `${seconds} s`;
  // From the UTC fields: an ISO string has six-digit years past 9999, which no fixed slice reads.
  const twoDigits = (value: number) => String(value).padStart(2, "0");
  return `${twoDigits(date.getUTCHours())}:${twoDigits(date.getUTCMinutes())}:${twoDigits(date.getUTCSeconds())} UTC`;
}

/** Where a sent transaction stands, for its Activity row. */
export interface SentState {
  pill: SentPill;
  /** Whether it may still reach a block: the row reads "Sending", not "Sent". */
  inFlight: boolean;
  /** Where it is, in a few words: "block 119", "in the pool". */
  where: string;
  /** A sentence for its details, when there is more to say; `undefined` otherwise. */
  note: string | undefined;
}

/**
 * Where `sent` stands, with `senderNonce` the sender's nonce as last read (`undefined` when not
 * read). A transaction the node no longer knows is Replaced once the sender's nonce has passed
 * its own: another transaction used that nonce, and this one can never be included.
 */
export function sentState(sent: SentTransaction, senderNonce: number | undefined): SentState {
  if (sent.answer.kind === "refused") {
    return { pill: "Refused", inFlight: false, where: "refused", note: `The node refused it: ${sent.answer.reason}.` };
  }
  const status = sent.status;
  if (status === undefined && sent.answer.kind === "unconfirmed") {
    return {
      pill: "Unconfirmed",
      inFlight: true,
      where: "answer lost",
      note: `The node's answer was lost (${sent.answer.reason}). The wallet asks for its status at each block.`,
    };
  }
  const kind = status?.kind ?? (sent.answer.kind === "accepted" ? sent.answer.where : "pool");
  switch (kind) {
    case "included": {
      const where = status?.kind === "included" ? `block ${status.height.toLocaleString("en-US")}` : "in a block";
      const delayed = status?.kind === "included" ? status.delayed : undefined;
      switch (delayed?.state) {
        case undefined:
          return { pill: "Included", inFlight: false, where, note: undefined };
        case "waiting":
          return {
            pill: "Delayed",
            inFlight: true,
            where: `${where}, releases at ${utcTime(delayed.releaseTime)}`,
            note: `The fee is paid. Its transfers wait for their release: the first block stamped ${utcTime(
              delayed.releaseTime,
            )} or later pays them. A config change of this account before then cancels them.`,
          };
        case "released":
          return {
            pill: "Released",
            inFlight: false,
            where,
            note: `A block released its transfers at ${utcTime(delayed.releaseTime)} or later, and paid them.`,
          };
        case "dropped":
          return {
            pill: "Dropped",
            inFlight: false,
            where,
            note:
              delayed.reason === "insufficient_funds"
                ? "At its release the balance did not cover the amounts, so the transfers were dropped. The fee was paid; the amounts never left."
                : "A config change of this account canceled its transfers. The fee was paid; the amounts never left.",
          };
      }
    }
    case "waiting":
      return {
        pill: "Waiting",
        inFlight: true,
        where: "held by the node",
        note: "The node holds it outside the pool until it can enter.",
      };
    case "unknown":
      if (senderNonce !== undefined && senderNonce > sent.nonce) {
        return {
          pill: "Replaced",
          inFlight: false,
          where: "not included",
          note: `Nonce ${sent.nonce} went to another transaction, so this one can never be included. Nothing was charged for it.`,
        };
      }
      return {
        pill: "Unknown",
        inFlight: false,
        where: "unknown to the node",
        note: "The node no longer knows it: its pool dropped it, or the devnet started over.",
      };
    default:
      return {
        pill: "Pending",
        inFlight: true,
        where: "in the pool",
        note:
          status?.kind === "pool" && status.priceBelowBase
            ? "Its price is below the next base price, so it waits for the base price to fall."
            : undefined,
      };
  }
}

/**
 * A sent log as stored, each entry with its list of transfers. A log written before a
 * transaction could pay several recipients holds one `to` per entry instead: it becomes that one
 * transfer of the entry's amount. Anything that is not a list reads as an empty log.
 */
export function normalizeSentLog(stored: unknown): SentTransaction[] {
  if (!Array.isArray(stored)) return [];
  return stored.map((entry: SentTransaction & { to?: string }) => {
    if (Array.isArray(entry.transfers)) return entry;
    const { to, ...rest } = entry;
    return { ...rest, transfers: [{ to: to ?? "", amount: entry.amount }] };
  });
}

/** The distinct recipients of `sent`, in the order its transfers first name them. */
export function recipientsOf(sent: SentTransaction): string[] {
  return [...new Set(sent.transfers.map((transfer) => transfer.to))];
}
