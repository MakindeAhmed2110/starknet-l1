/**
 * The node API as the wallet calls it: JSON-RPC 2.0 at `POST /v0`, straight from the browser,
 * with params by name. These are the methods `docs/DEVNET.md` lists under "The JSON-RPC API",
 * with the shapes and error codes given there: this file is the only place that knows the wire
 * format. Fields are snake_case on the wire; the parsers also take
 * camelCase.
 */

import { networkSchemes } from "./networkSchemes.mjs";
import type { ChangeView, DefinitionView, SignerSetName } from "./signer/protocol";

/** The node API's URL: dev-01's endpoint in a deployment, a local devnet's by default. */
export const NODE_API_URL = process.env.NEXT_PUBLIC_SPQ_RPC_URL ?? "http://127.0.0.1:9545/v0";

/** The version the signer puts in each transaction (`TransactionVersion::V1`). */
export const WALLET_TX_VERSION = 1;

/** The most calls the node takes in one batch (the part's "Limits"); longer lists go in several. */
export const MAX_BATCH_CALLS = 50;

/** What the network is, from spq_getNetwork. */
export interface NetworkInfo {
  apiVersion: string | undefined;
  /** The network id every transaction names. */
  networkId: number;
  /** The genesis block's hash: a devnet that starts over has a new one. */
  genesisHash: string | undefined;
  /** All enabled schemes, in the order used to derive funded accounts. */
  schemes: [string, ...string[]];
  /** The transaction versions the node accepts, in strictly increasing order. */
  txVersions: number[];
  /** The block interval the network targets, in seconds. */
  blockIntervalSecs: number | undefined;
  /** How far ahead of a node's clock a block's timestamp may run, in seconds. */
  maxFutureTimestampSecs: number | undefined;
  /** How many accounts the devnet funds at genesis; `undefined` off a devnet. */
  fundedAccounts: number | undefined;
  /**
   * The shortest and the longest transfer delay the network allows, in seconds, from the
   * `delay_params` the node reports; `undefined` from a node that reports none.
   */
  transferDelays: TransferDelays | undefined;
  /**
   * The rest of the node's `delay_params`, what a config change must keep to; `undefined` from a
   * node that reports none, or none whole.
   */
  delayParams: DelayParams | undefined;
  /** The commit the node was built from, when the build recorded one. */
  nodeCommit: string | undefined;
}

/** The bounds on the transfer delay an account may set, in seconds. */
export interface TransferDelays {
  /** The shortest an account with a guardian may set. */
  minSecs: number;
  maxSecs: number;
}

/** The network's rules of delays and config changes, from `spq_getNetwork`'s `delay_params`. */
export interface DelayParams {
  /** The longest owner delay an account may set, in seconds. */
  maxOwnerDelaySecs: number;
  /** The longest recovery delay an account may set besides never, in seconds. */
  maxRecoveryDelaySecs: number;
  /** How long each alert level delays a follower's transfers, level 1 first, in seconds. */
  alertDelaysSecs: number[];
  /** The only accounts a config may name as watchtowers, and whose alerts the network takes. */
  watchtowers: string[];
  /** The most a config change may name as its priority, in base units per unit of gas, a decimal string. */
  maxConfigChangeTip: string;
  /** The most an alert may name as its priority, likewise. */
  maxAlertTip: string;
}

/** The chain's tip, from spq_getTip. */
export interface Tip {
  hash: string;
  height: number;
  /** The tip's block timestamp, in seconds since the Unix epoch. */
  timestamp: number;
  /** The next block's base price per unit of gas, a decimal string. */
  nextBasePrice: string;
}

/** An account at the tip, from spq_getAccount. */
export interface AccountState {
  address: string;
  /** Whether the account has a record. One without a record has balance 0 and nonce 0. */
  exists: boolean;
  /** The balance in base units, a decimal string. */
  balance: string;
  /** The nonce its next transaction must carry. */
  nonce: number;
  /** The hash of its transaction in the pool; `undefined` when it has none. */
  poolTx: string | undefined;
  /** The height of the tip the node read. */
  tipHeight: number | undefined;
  /** The hash of the tip the node read. */
  tipHash: string | undefined;
  /** Its config at the tip; `undefined` when omitted by an older node. */
  config: AccountConfig | undefined;
  /** The alert it raised last, active or expired; `undefined` for an account that never raised one. */
  alert?: AccountAlert | undefined;
}

/** An account's config at the tip, from spq_getAccount's `config`. */
export interface AccountConfig {
  /** The tip's timestamp, in seconds: the time the rest is at, and the time the node judges a submission at. */
  timestamp: number;
  /** The definition in force: what signs for the account and how long its transfers wait. */
  inForce: DefinitionView;
  /** How many times the account's delayed transfers were canceled: each config change cancels them. */
  cancelCount: number;
  /** The config change the account requested last, due or not; `undefined` for none. */
  pendingChange: PendingChange | undefined;
  /** Whether a config change waits and is not due yet: the node refuses transfers until it is. */
  transfersBlocked: boolean;
}

/**
 * The alert an account raised last, from `spq_getAccount`'s `alert`: only a watchtower's alerts
 * are taken. The record keeps it after it expires, since nothing lowers one.
 */
export interface AccountAlert {
  /** 1 to the number of the network's alert steps. */
  level: number;
  /** The timestamp of the block that first raised it, in seconds; one that rose while active keeps it. */
  raisedAt: number;
  /** The first block timestamp at which it is not active, in seconds. */
  expiresAt: number;
}

/** A config change an account requested, from `spq_getAccount`'s `config.pending_change`. */
export interface PendingChange {
  /** The fields it sets; a change that sets none cancels the delayed transfers and does nothing else. */
  change: ChangeView;
  signerSet: SignerSetName;
  /** The timestamp of the block that requested it, in seconds. */
  requestedAt: number;
  /** The first block timestamp at which it is due unless an alert holds it. */
  ownDueTime: number;
  /** While alerts hold it, the first block timestamp at which none is active; `undefined` when none holds it. */
  heldUntil: number | undefined;
  /** Whether it is due at the tip, and so in force. */
  due: boolean;
}

/** Where a delayed transfer stands, from spq_getTransactionStatus's `delayed`. */
export interface DelayedStatus {
  state: "waiting" | "released" | "dropped";
  /** Why it was dropped: a config change canceled it, or the balance did not cover it at its release. */
  reason: "canceled" | "insufficient_funds" | undefined;
  /** The first block timestamp at which it may be (or for a dropped one could have been) released, in seconds. */
  releaseTime: number;
  /**
   * The block that released or dropped it; `undefined` while it waits, and for one a config
   * change canceled (dropped, `canceled`) until a block drops it.
   */
  blockHash: string | undefined;
  /**
   * That block's height, which the wallet reads by its hash once the status names one; `undefined`
   * while it waits, or when the read failed.
   */
  blockHeight?: number;
}

/** One transfer of a transaction in a block. */
export interface BlockTransfer {
  recipient: string;
  /** In base units, a decimal string. */
  amount: string;
}

/** What an action does, as spq_getBlock names it. */
export const ACTION_NAMES = ["transfers", "change_definition", "alert"] as const;
export type ActionName = (typeof ACTION_NAMES)[number];

/** A transaction's body as spq_getBlock decodes it: an action, with no authorization. */
export interface BlockTx {
  hash: string;
  /** The account that pays. */
  sender: string;
  nonce: number;
  /** The most it pays per unit of gas, a decimal string. */
  price: string;
  /** The most of that which goes to the producer, a decimal string. */
  priority: string;
  /** What the action does. */
  action: ActionName;
  /** The transfers of an action of transfers, in order; empty for anything else. */
  transfers: BlockTransfer[];
  /**
   * Whether its transfers wait for a release: their amounts move in the block that releases
   * them, not in this one. False for any other action, and in a block off the current chain,
   * whose effects the node does not give.
   */
  delayed: boolean;
  /** Its metadata, 32 bytes as `0x` hex; absent for none. */
  metadata?: string;
}

/** What a block's release phase did with a delayed transfer, as spq_getBlock names it. */
export const RELEASE_OUTCOMES = ["released", "rescheduled", "dropped"] as const;

/** A delayed transfer a block's release phase examined, from spq_getBlock with `releases`. */
export interface BlockRelease {
  /** The hash of the transaction that requested it, which a block before this one includes. */
  hash: string;
  /** The account that requested it. */
  sender: string;
  outcome: (typeof RELEASE_OUTCOMES)[number];
}

/**
 * The most releases the wallet reads from one block: far more than a block's release gas pays
 * for, so only a malformed answer has more.
 */
export const MAX_BLOCK_RELEASES = 10_000;

/** What a read of several blocks found. */
export interface BlockReads {
  /** The blocks read, by height. */
  blocks: Map<number, BlockInfo>;
  /** The heights the node has no block at: its answer was `null`. */
  missing: number[];
  /** The heights whose read failed, or whose answer is malformed or names another height. */
  failed: number[];
  /** The first failure, for a message; `undefined` when none failed. */
  problem: string | undefined;
}

/** A block, from spq_getBlock. */
export interface BlockInfo {
  hash: string;
  height: number;
  parentHash: string;
  /** In seconds since the Unix epoch. */
  timestamp: number;
  /** The gas its transactions used. */
  gas: number;
  /** The base price per unit of gas in this block, a decimal string. */
  basePrice: string;
  /** Where the block's reward went: its producer's address. */
  rewardAddress: string;
  /** Its transactions' hashes, in block order. */
  txHashes: string[];
  /** Its transactions' bodies, in block order; `undefined` when they were not asked for or the node does not hold them all. */
  transactions: BlockTx[] | undefined;
  /**
   * The delayed transfers its release phase examined, in order; `undefined` when they were not
   * asked for, or for a block off the current chain.
   */
  releases: BlockRelease[] | undefined;
}

/** The names of the node's refusals, by JSON-RPC error code (the part's "Errors" table). */
export const REFUSAL_NAMES: Readonly<Record<number, string>> = {
  1: "MALFORMED_TRANSACTION",
  2: "INVALID_SIGNATURE",
  3: "NEVER_INCLUDABLE",
  4: "NONCE_EXPIRED",
  5: "NONCE_AHEAD",
  7: "BALANCE_NOT_COVERED",
  8: "POOL_FULL",
  9: "MARGIN_NOT_MET",
  10: "WAITING_FULL",
  11: "RULE_NOT_MET",
  31: "TRANSFER_BLOCKED",
  32: "CHANGE_WEAKER_THAN_PENDING",
  33: "CHANGE_INSIDE_SPACING",
  34: "SIGNER_SET_NOT_ALLOWED",
  35: "PRIORITY_ABOVE_CAP",
  36: "WATCHTOWER_NOT_ON_WHITELIST",
  37: "CONFIG_NAMES_ITSELF",
  38: "ALERT_LEVEL_NAMES_NO_STEP",
  39: "ALERT_NOT_ABOVE_ACTIVE",
  20: "TIP_MOVED",
  21: "BROKEN_STATE",
};

/**
 * Where a submitted transaction went, from spq_submitTransaction; a refusal is its error.
 * `unconfirmed` is the wallet's own: the request failed in transport (no answer, a timeout, a
 * page that is not JSON), so the node may or may not hold the transaction, and the wallet asks
 * for its status as for an accepted one.
 */
export type SubmitOutcome =
  | { kind: "accepted"; hash: string; where: "pool" | "waiting" | "included" }
  | { kind: "unconfirmed"; hash: string; reason: string }
  | {
      kind: "refused";
      reason: string;
      /** The refusal's name, such as NONCE_AHEAD; `undefined` for a code the wallet does not know. */
      code: string | undefined;
      /** The nonce the account is at, for NONCE_EXPIRED and NONCE_AHEAD. */
      expectedNonce?: number;
      /** The account's transaction in the pool, for MARGIN_NOT_MET. */
      poolTx?: string;
      /**
       * The rule of execution that refuses it, for RULE_NOT_MET, as the node names it (the
       * executor's `TxFailure`, such as `NotAKey`).
       */
      rule?: string;
    };

/** A transaction's status, from spq_getTransactionStatus. */
export type TxStatus =
  | { kind: "unknown" }
  | { kind: "pool"; priceBelowBase: boolean }
  | { kind: "waiting" }
  | {
      kind: "included";
      blockHash: string;
      height: number;
      position: number;
      depth: number;
      /** The delayed transfer it requested; `undefined` for one paid in its block. */
      delayed?: DelayedStatus;
    };

/** The code of the error for a request the network refused before any node saw it (HTTP 403). */
export const EDGE_REFUSED = 403;
/** The code of the error for a request the node did not answer in time. */
export const TIMED_OUT = 408;
/** How long the wallet waits for the node to answer one request, in milliseconds. */
export const REQUEST_TIMEOUT_MS = 15_000;

/** A JSON-RPC error the node answered with, or a request that got no answer. */
export class NodeApiError extends Error {
  constructor(
    readonly code: number,
    message: string,
    readonly data: unknown,
  ) {
    // The message may carry the node's text, and the sent log stores it.
    super(capped(message));
    this.name = "NodeApiError";
  }
}

interface Call {
  method: string;
  /** Params by name; `undefined` for a method that takes none. */
  params: Record<string, unknown> | undefined;
}

/**
 * One request's outcome. An error is `answered` when the node answered this request's id with
 * it; otherwise nothing answered the request itself (no item with its id, or an error with no
 * id), and the node may still have acted on it.
 */
type Outcome = { result: unknown } | { error: NodeApiError; answered: boolean };

/**
 * The state of `address` in `states`, an answer of `NodeApi.accounts`; throws the node's error
 * for it, or one saying the node answered nothing for it.
 */
export function accountIn(states: ReadonlyMap<string, AccountState | NodeApiError>, address: string): AccountState {
  const state = states.get(address);
  if (state === undefined) throw new NodeApiError(-32603, "the node answered no result", undefined);
  if (state instanceof NodeApiError) throw state;
  return state;
}

/** The node API at `endpoint`. */
export class NodeApi {
  private nextId = 1;

  constructor(
    private readonly endpoint: string = NODE_API_URL,
    private readonly fetchImpl: typeof fetch = (input, init) => fetch(input, init),
    /** How long to wait for one answer, in milliseconds. */
    private readonly timeoutMs: number = REQUEST_TIMEOUT_MS,
  ) {}

  async network(): Promise<NetworkInfo> {
    return parseNetwork(await this.call("spq_getNetwork", undefined));
  }

  async tip(): Promise<Tip> {
    return parseTip(await this.call("spq_getTip", undefined));
  }

  /** The account at `address`. Throws a `NodeApiError` when the read fails. */
  async account(address: string): Promise<AccountState> {
    return accountIn(await this.accounts([address]), address);
  }

  /**
   * Every address's account, read in batches of at most `MAX_BATCH_CALLS`. A failed read maps to
   * its error.
   */
  async accounts(addresses: string[]): Promise<Map<string, AccountState | NodeApiError>> {
    const outcomes = await this.batch(
      addresses.map((address) => ({ method: "spq_getAccount", params: { address } })),
    );
    const accounts = new Map<string, AccountState | NodeApiError>();
    addresses.forEach((address, index) => {
      const outcome = outcomes[index];
      if (outcome === undefined) {
        accounts.set(address, new NodeApiError(-32603, "the node answered no result", undefined));
      } else if ("error" in outcome) {
        accounts.set(address, outcome.error);
      } else {
        // A malformed result is that address's error, not the whole read's.
        try {
          accounts.set(address, parseAccount(address, outcome.result));
        } catch (error) {
          accounts.set(address, asNodeApiError(error));
        }
      }
    });
    return accounts;
  }

  /**
   * Submits the signed transaction `raw` (0x hex), whose hash is `hash`, and says what became of
   * it. A refusal is an answer. So is a failure after the request may have reached the node:
   * `unconfirmed`, since the node may hold the transaction and the wallet asks for its status.
   * A request the network refused before any node saw it (`EDGE_REFUSED`) throws: nothing was
   * sent.
   */
  async submitSigned(raw: string, hash: string): Promise<SubmitOutcome> {
    try {
      return await this.submit(raw);
    } catch (error) {
      if (error instanceof NodeApiError && error.code === EDGE_REFUSED) {
        throw error;
      }
      return { kind: "unconfirmed", hash, reason: capped(error instanceof Error ? error.message : String(error)) };
    }
  }

  /** Submits the canonical encoding `raw` (0x hex). A refusal is an answer, not an exception. */
  async submit(raw: string): Promise<SubmitOutcome> {
    const [outcome] = await this.batch([{ method: "spq_submitTransaction", params: { transaction: raw } }]);
    if (outcome === undefined) {
      throw new NodeApiError(-32603, "the node answered no result", undefined);
    }
    if ("error" in outcome) {
      // Only an error the node gave this request is a refusal. An answer to nothing in
      // particular (a gateway's error body, an error with no id) says nothing about the
      // transaction, so it throws, and `submitSigned` takes it as unconfirmed.
      if (!outcome.answered) {
        throw outcome.error;
      }
      return refusal(outcome.error);
    }
    return parseSubmit(outcome.result);
  }

  /**
   * The blocks at `heights` on the node's current chain, with their transactions' bodies and
   * their releases when `bodies` is set, read in batches of at most `MAX_BATCH_CALLS`: the blocks read, the heights
   * the node answered it has no block at (`null`), and the heights whose read failed or whose
   * answer is malformed or names another height, with the first such problem.
   */
  async blocks(heights: number[], bodies: boolean): Promise<BlockReads> {
    const outcomes = await this.batch(
      heights.map((height) => ({ method: "spq_getBlock", params: { block_id: height, bodies, releases: bodies } })),
    );
    const reads: BlockReads = { blocks: new Map(), missing: [], failed: [], problem: undefined };
    const fail = (height: number, problem: string) => {
      reads.failed.push(height);
      reads.problem ??= `block ${height}: ${problem}`;
    };
    heights.forEach((height, index) => {
      const outcome = outcomes[index];
      if (outcome === undefined) return fail(height, "no answer");
      if ("error" in outcome) return fail(height, outcome.error.message);
      if (outcome.result === null) {
        reads.missing.push(height);
        return;
      }
      try {
        const block = parseBlock(outcome.result);
        if (block.height !== height) return fail(height, `the node answered block ${block.height}`);
        reads.blocks.set(height, block);
      } catch (error) {
        fail(height, error instanceof Error ? error.message : String(error));
      }
    });
    return reads;
  }

  /**
   * The height of the block on the node's current chain that includes each of `hashes`, read in
   * batches of at most `MAX_BATCH_CALLS`; `null` for one the node gives another status, which the
   * chain does not include. A hash whose read failed or is malformed is left out.
   */
  async includedHeights(hashes: string[]): Promise<Map<string, number | null>> {
    const outcomes = await this.batch(
      hashes.map((hash) => ({ method: "spq_getTransactionStatus", params: { hash } })),
    );
    const heights = new Map<string, number | null>();
    hashes.forEach((hash, index) => {
      const outcome = outcomes[index];
      if (outcome === undefined || "error" in outcome) return;
      try {
        const status = parseStatus(outcome.result);
        heights.set(hash, status.kind === "included" ? status.height : null);
      } catch {
        // Left out, as a failed read is.
      }
    });
    return heights;
  }

  /**
   * Every hash's status, read in batches of at most `MAX_BATCH_CALLS`. A hash whose read failed,
   * or whose result is malformed, is left out: the wallet keeps the status it had, since a failed
   * read says nothing about the transaction. For an included transaction whose delayed transfer
   * a block released or dropped, a second batch of `spq_getBlock` reads, without bodies, sets
   * `delayed.blockHeight`; a failed read, a malformed block or one with another hash leaves it
   * unset.
   */
  async statuses(hashes: string[]): Promise<Map<string, TxStatus>> {
    const outcomes = await this.batch(
      hashes.map((hash) => ({ method: "spq_getTransactionStatus", params: { hash } })),
    );
    const statuses = new Map<string, TxStatus>();
    hashes.forEach((hash, index) => {
      const outcome = outcomes[index];
      if (outcome === undefined || "error" in outcome) {
        return;
      }
      try {
        statuses.set(hash, parseStatus(outcome.result));
      } catch {
        // Left out, as a failed read is.
      }
    });
    // The block that released or dropped a delayed transfer, by height: Activity places the
    // amounts it moved in the balance change that holds it.
    const settled = [...statuses.values()].flatMap((status) =>
      status.kind === "included" && status.delayed?.blockHash !== undefined ? [status.delayed] : [],
    );
    const blockReads = await this.batch(
      settled.map((delayed) => ({ method: "spq_getBlock", params: { block_id: delayed.blockHash, bodies: false } })),
    ).catch(() => [] as Outcome[]);
    settled.forEach((delayed, index) => {
      const outcome = blockReads[index];
      if (outcome === undefined || "error" in outcome || outcome.result === null) return;
      try {
        // Checked as every block read is, and only the block asked for gives its height.
        const block = parseBlock(outcome.result);
        if (block.hash === delayed.blockHash) delayed.blockHeight = block.height;
      } catch {
        // Left without a height, as a failed read is.
      }
    });
    return statuses;
  }

  private async call(method: string, params: Record<string, unknown> | undefined): Promise<unknown> {
    const [outcome] = await this.batch([{ method, params }]);
    if (outcome === undefined) {
      throw new NodeApiError(-32603, "the node answered no result", undefined);
    }
    if ("error" in outcome) {
      throw outcome.error;
    }
    return outcome.result;
  }

  /** Sends `calls` in batches of at most `MAX_BATCH_CALLS`, and returns their outcomes in order. */
  private async batch(calls: Call[]): Promise<Outcome[]> {
    const outcomes: Outcome[] = [];
    for (let start = 0; start < calls.length; start += MAX_BATCH_CALLS) {
      outcomes.push(...(await this.oneBatch(calls.slice(start, start + MAX_BATCH_CALLS))));
    }
    return outcomes;
  }

  /** Sends `calls` as one JSON-RPC batch and returns their outcomes in the same order. */
  private async oneBatch(calls: Call[]): Promise<Outcome[]> {
    if (calls.length === 0) {
      return [];
    }
    const requests = calls.map((call) => ({
      jsonrpc: "2.0",
      id: this.nextId++,
      method: call.method,
      ...(call.params === undefined ? {} : { params: call.params }),
    }));
    // A request with no deadline could hang the poll, which runs one at a time, for good.
    const signal = AbortSignal.timeout(this.timeoutMs);
    let answer: unknown;
    try {
      const response = await this.fetchImpl(this.endpoint, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(requests),
        signal,
      });
      if (response.status === 403) {
        throw new NodeApiError(
          EDGE_REFUSED,
          "the node's endpoint refused this request (403): it may answer only some networks",
          undefined,
        );
      }
      answer = await response.json();
    } catch (error) {
      if (signal.aborted) {
        throw new NodeApiError(TIMED_OUT, `the node did not answer within ${this.timeoutMs / 1_000} s`, undefined);
      }
      throw error;
    }
    const answers = Array.isArray(answer) ? answer : [answer];
    const byId = new Map<unknown, Record<string, unknown>>();
    let unmatched: NodeApiError | undefined;
    for (const item of answers) {
      if (typeof item !== "object" || item === null) {
        continue;
      }
      const record = item as Record<string, unknown>;
      if (record.id === null || record.id === undefined) {
        unmatched = toError(record.error);
      } else {
        byId.set(record.id, record);
      }
    }
    return requests.map((request): Outcome => {
      const record = byId.get(request.id);
      if (record === undefined) {
        return {
          error: unmatched ?? new NodeApiError(-32603, `no answer to ${request.method}`, undefined),
          answered: false,
        };
      }
      if ("error" in record && record.error !== undefined && record.error !== null) {
        return { error: toError(record.error), answered: true };
      }
      return { result: record.result };
    });
  }
}

function asNodeApiError(error: unknown): NodeApiError {
  return error instanceof NodeApiError
    ? error
    : new NodeApiError(-32603, error instanceof Error ? error.message : String(error), undefined);
}

/**
 * The most characters of the node's text the wallet keeps in an error or a refusal, which the
 * sent log stores: a longer answer would fill the browser's storage.
 */
export const MAX_NODE_TEXT = 500;

/** `text`, cut to [`MAX_NODE_TEXT`] characters with an ellipsis when longer. */
function capped(text: string): string {
  return text.length > MAX_NODE_TEXT ? `${text.slice(0, MAX_NODE_TEXT)}…` : text;
}

function toError(value: unknown): NodeApiError {
  const error = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>;
  const code = typeof error.code === "number" ? error.code : -32603;
  const name = typeof error.message === "string" ? error.message : "the node answered an error";
  // JSON-RPC's own errors carry their detail as a string in `data` ("Invalid params" names the
  // parameter and why), so it goes in the message a person reads.
  const message = typeof error.data === "string" && error.data !== "" ? `${name}: ${error.data}` : name;
  return new NodeApiError(code, message, error.data);
}

/** A submission's error as a refusal, with the fields the part's "Errors" table names. */
function refusal(error: NodeApiError): SubmitOutcome {
  const data = (typeof error.data === "object" && error.data !== null ? error.data : {}) as Record<string, unknown>;
  const code = REFUSAL_NAMES[error.code];
  const outcome: SubmitOutcome = { kind: "refused", reason: capped(refusalText(code, error.message, data)), code };
  const expectedNonce = field(data, "expectedNonce");
  if (typeof expectedNonce === "number") {
    outcome.expectedNonce = expectedNonce;
  }
  const poolTx = field(data, "poolTx");
  if (typeof poolTx === "string") {
    outcome.poolTx = capped(poolTx);
  }
  const rule = field(data, "rule");
  if (code === "RULE_NOT_MET" && typeof rule === "string") {
    outcome.rule = capped(rule);
  }
  return outcome;
}

/**
 * What the refusal named `code` means, for a person: the node's message is only the name, and
 * its detail is in `data`. A code the wallet does not know keeps the node's `message`.
 */
function refusalText(code: string | undefined, message: string, data: Record<string, unknown>): string {
  const expectedNonce = field(data, "expectedNonce");
  const nonceText = typeof expectedNonce === "number" ? ` ${expectedNonce}` : "";
  switch (code) {
    case "MALFORMED_TRANSACTION": {
      const reason = field(data, "reason");
      return `the transaction does not decode${typeof reason === "string" ? `: ${reason}` : ""} (${code})`;
    }
    case "INVALID_SIGNATURE":
      return `the signature does not verify for this account (${code})`;
    case "NEVER_INCLUDABLE":
      return `no block can ever include this transaction (${code})`;
    case "NONCE_EXPIRED":
      return `the account already used this nonce: its next is${nonceText} (${code})`;
    case "NONCE_AHEAD":
      return `the nonce is ahead of the account's${nonceText}: an account has one transaction in flight at a time (${code})`;
    case "BALANCE_NOT_COVERED":
      return `the balance does not cover the most this transaction can cost (${code})`;
    case "POOL_FULL":
      return `the node's pool is full and this transaction pays too little to enter it (${code})`;
    case "MARGIN_NOT_MET":
      return `the account already has a transaction in the pool, and this one does not outbid it (${code})`;
    case "WAITING_FULL":
      return `the node has no room to keep this transaction until it can enter the pool (${code})`;
    case "RULE_NOT_MET": {
      const rule = field(data, "rule");
      return `a rule of execution refuses it at the tip${typeof rule === "string" ? `: ${rule}` : ""} (${code})`;
    }
    case "TRANSFER_BLOCKED":
      return `the account's pending config change is not due yet, and blocks its transfers until it is (${code})`;
    case "CHANGE_WEAKER_THAN_PENDING": {
      const pending = field(data, "pendingSignerSet");
      return `a weaker signer set cannot replace the pending change${typeof pending === "string" ? `, signed by ${pending}` : ""} (${code})`;
    }
    case "CHANGE_INSIDE_SPACING": {
      const end = field(data, "spacingEnd");
      return `a change of the pending one's signer set must wait for the spacing to end${typeof end === "number" ? `, at ${end}` : ""} (${code})`;
    }
    case "SIGNER_SET_NOT_ALLOWED": {
      const set = field(data, "signerSet");
      return `the account does not allow this action signed by ${typeof set === "string" ? set : "this signer set"} (${code})`;
    }
    case "PRIORITY_ABOVE_CAP": {
      const priority = field(data, "priority");
      const cap = field(data, "cap");
      return `the priority${typeof priority === "string" ? ` ${priority}` : ""} is above the network's cap${typeof cap === "string" ? ` of ${cap}` : ""} (${code})`;
    }
    case "WATCHTOWER_NOT_ON_WHITELIST":
      return `the watchtower is not on the network's whitelist (${code})`;
    case "CONFIG_NAMES_ITSELF":
      return `a config cannot name its own account as its guardian or a watchtower (${code})`;
    case "ALERT_LEVEL_NAMES_NO_STEP":
      return `the alert's level names no step of the network's table (${code})`;
    case "ALERT_NOT_ABOVE_ACTIVE": {
      const active = field(data, "activeLevel");
      return `the alert is not above the active one${typeof active === "number" ? `, at level ${active}` : ""} (${code})`;
    }
    case "BROKEN_STATE": {
      const reason = field(data, "reason");
      return `the node's state breaks one of its own rules${typeof reason === "string" ? `: ${reason}` : ""}, which is the node's fault, not this transaction's (${code})`;
    }
    default:
      return message;
  }
}

/** The field named `camelName`, or its snake_case spelling. */
function field(record: Record<string, unknown>, camelName: string): unknown {
  if (camelName in record) {
    return record[camelName];
  }
  const snakeName = camelName.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
  return record[snakeName];
}

function asRecord(value: unknown, what: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new NodeApiError(-32603, `the node's ${what} is not an object`, value);
  }
  return value as Record<string, unknown>;
}

function asNumber(value: unknown, what: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new NodeApiError(-32603, `the node's ${what} is not a whole number`, value);
  }
  return value;
}

/** The largest u128, the type of every amount and price the node sends, and its 39 digits. */
const MAX_U128 = 2n ** 128n - 1n;
const MAX_DECIMAL_DIGITS = 39;

/**
 * `value`, a canonical decimal of at most `MAX_U128`. Its length is checked before it is read
 * as a number, so a long answer is refused without the work of parsing it.
 */
function asDecimal(value: unknown, what: string): string {
  if (
    typeof value !== "string" ||
    value.length > MAX_DECIMAL_DIGITS ||
    !/^(0|[1-9]\d*)$/.test(value) ||
    BigInt(value) > MAX_U128
  ) {
    throw new NodeApiError(-32603, `the node's ${what} is not a decimal amount`, value);
  }
  return value;
}

/** The bytes of a hash, key hash or address: the longest hex value the node sends. */
const DIGEST_BYTES = 32;

/** The most key hashes a definition lists, as `ledger_core`'s `MAX_KEYS`. */
export const MAX_KEYS = 8;

/** The most watchtowers a definition names, as `ledger_core`'s `MAX_WATCHTOWERS`. */
export const MAX_WATCHTOWERS = 8;

/** The most watchtowers a network lists, as `ledger_core`'s `MAX_WHITELISTED_WATCHTOWERS`. */
export const MAX_WHITELISTED_WATCHTOWERS = 64;

/** The most steps of a network's alert delays, as `ledger_core`'s `MAX_ALERT_STEPS`. */
export const MAX_ALERT_STEPS = 3;

/**
 * `value` as lowercase 0x hex of at most `maxBytes` bytes. The cap keeps a node's oversized value
 * out of the wallet's state, which it saves in the browser's storage.
 */
function asHex(value: unknown, what: string, maxBytes = DIGEST_BYTES): string {
  if (typeof value !== "string" || !/^0x[0-9a-fA-F]*$/.test(value)) {
    throw new NodeApiError(-32603, `the node's ${what} is not 0x hex`, value);
  }
  if (value.length > 2 + 2 * maxBytes) {
    throw new NodeApiError(-32603, `the node's ${what} is longer than ${maxBytes} bytes`, value.slice(0, 80));
  }
  if (value.length % 2 !== 0) {
    throw new NodeApiError(-32603, `the node's ${what} is not a whole number of bytes`, value.slice(0, 80));
  }
  return value.toLowerCase();
}

/** `list` as a list of at most `maxLength` values, each read by `read`. */
function cappedList<T>(list: unknown, what: string, maxLength: number, read: (each: unknown) => T): T[] {
  if (!Array.isArray(list)) throw new NodeApiError(-32603, `the node's ${what} is not a list`, list);
  if (list.length > maxLength) {
    throw new NodeApiError(-32603, `the node lists ${list.length} ${what}, above the ${maxLength} it may`, list.length);
  }
  return list.map(read);
}

/** A definition's list of hashes or addresses, at most `maxLength` of them. */
function hexList(list: unknown, what: string, maxLength: number): string[] {
  return cappedList(list, what, maxLength, (each) => asHex(each, what));
}

function optionalNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) ? value : undefined;
}

function optionalString(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}

/** A transaction version occupies one byte, so at most 256 distinct versions can be listed. */
const MAX_TX_VERSIONS = 256;

function parseTxVersions(value: unknown): number[] {
  let previous = -1;
  return cappedList(value, "transaction versions", MAX_TX_VERSIONS, (each) => {
    const version = asNumber(each, "transaction version");
    if (version >= MAX_TX_VERSIONS || version <= previous) {
      throw new NodeApiError(-32603, "the node's transaction versions must be strictly increasing bytes", value);
    }
    previous = version;
    return version;
  });
}

export function parseNetwork(value: unknown): NetworkInfo {
  const record = asRecord(value, "network");
  const txVersions = parseTxVersions(field(record, "txVersions"));
  const schemes = networkSchemes(record.schemes);
  if (schemes === undefined) {
    throw new NodeApiError(-32603, "expected increasing, supported signature scheme IDs", record.schemes);
  }
  const genesisHash = field(record, "genesisHash");
  return {
    apiVersion: optionalString(field(record, "apiVersion")),
    networkId: asNumber(field(record, "networkId"), "network id"),
    genesisHash: genesisHash === undefined || genesisHash === null ? undefined : asHex(genesisHash, "genesis hash"),
    schemes,
    txVersions,
    blockIntervalSecs: optionalNumber(field(record, "blockIntervalSecs")),
    maxFutureTimestampSecs: optionalNumber(field(record, "maxFutureTimestampSecs")),
    fundedAccounts: optionalNumber(field(record, "fundedAccounts")),
    nodeCommit: optionalString(field(record, "nodeCommit")),
    transferDelays: parseTransferDelays(field(record, "delayParams")),
    delayParams: parseDelayParams(field(record, "delayParams")),
  };
}

/** The config-change rules of a network's `delay_params`, or `undefined` if any is missing or malformed. */
function parseDelayParams(value: unknown): DelayParams | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return undefined;
  }
  const record = value as Record<string, unknown>;
  try {
    return {
      maxOwnerDelaySecs: asNumber(field(record, "maxOwnerDelaySeconds"), "owner delay bound"),
      maxRecoveryDelaySecs: asNumber(field(record, "maxRecoveryDelaySeconds"), "recovery delay bound"),
      alertDelaysSecs: cappedList(field(record, "alertDelaysSeconds"), "alert delays", MAX_ALERT_STEPS, (each) =>
        asNumber(each, "alert delays"),
      ),
      watchtowers: hexList(field(record, "watchtowers"), "watchtowers", MAX_WHITELISTED_WATCHTOWERS),
      maxConfigChangeTip: asDecimal(field(record, "maxConfigChangeTip"), "config change tip cap"),
      maxAlertTip: asDecimal(field(record, "maxAlertTip"), "alert tip cap"),
    };
  } catch {
    return undefined;
  }
}

/** The transfer delays of a network's `delay_params`, or `undefined` if it has no whole pair. */
function parseTransferDelays(value: unknown): TransferDelays | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return undefined;
  }
  const record = value as Record<string, unknown>;
  const minSecs = optionalNumber(field(record, "minTransferDelaySeconds"));
  const maxSecs = optionalNumber(field(record, "maxTransferDelaySeconds"));
  return minSecs === undefined || maxSecs === undefined || minSecs > maxSecs ? undefined : { minSecs, maxSecs };
}

export function parseTip(value: unknown): Tip {
  const record = asRecord(value, "tip");
  return {
    hash: asHex(field(record, "hash"), "tip hash"),
    height: asNumber(field(record, "height"), "tip height"),
    timestamp: asNumber(field(record, "timestamp"), "tip timestamp"),
    nextBasePrice: asDecimal(field(record, "nextBasePrice"), "base price"),
  };
}

export function parseAccount(address: string, value: unknown): AccountState {
  const record = asRecord(value, "account");
  const tip = field(record, "tip");
  const poolTx = field(record, "poolTx");
  return {
    address,
    exists: field(record, "exists") === true,
    balance: asDecimal(field(record, "balance"), "balance"),
    nonce: asNumber(field(record, "nonce"), "nonce"),
    poolTx: poolTx === undefined || poolTx === null ? undefined : asHex(poolTx, "pool transaction"),
    tipHeight:
      typeof tip === "object" && tip !== null ? optionalNumber((tip as Record<string, unknown>).height) : undefined,
    tipHash:
      typeof tip === "object" && tip !== null && typeof (tip as Record<string, unknown>).hash === "string"
        ? asHex((tip as Record<string, unknown>).hash, "tip hash")
        : undefined,
    config: parseConfig(field(record, "config")),
    alert: parseAlert(field(record, "alert")),
  };
}

function parseAlert(value: unknown): AccountAlert | undefined {
  if (value === undefined || value === null) {
    return undefined;
  }
  const record = asRecord(value, "alert");
  return {
    level: asNumber(field(record, "level"), "alert level"),
    raisedAt: asNumber(field(record, "raisedAt"), "alert time"),
    expiresAt: asNumber(field(record, "expiresAt"), "alert expiry"),
  };
}

function parseConfig(value: unknown): AccountConfig | undefined {
  if (value === undefined || value === null) {
    return undefined;
  }
  const record = asRecord(value, "config");
  const pending = field(record, "pendingChange");
  return {
    timestamp: asNumber(field(record, "timestamp"), "config timestamp"),
    inForce: parseDefinition(field(record, "inForce")),
    cancelCount: asNumber(field(record, "cancelCount"), "cancel count"),
    pendingChange: pending === undefined || pending === null ? undefined : parsePendingChange(pending),
    transfersBlocked: field(record, "transfersBlocked") === true,
  };
}

const SIGNER_SETS: readonly SignerSetName[] = ["owner", "both", "guardian"];

function parsePendingChange(value: unknown): PendingChange {
  const record = asRecord(value, "pending change");
  const signerSet = field(record, "signerSet");
  if (typeof signerSet !== "string" || !(SIGNER_SETS as readonly string[]).includes(signerSet)) {
    throw new NodeApiError(-32603, "the node's pending change names no signer set the wallet knows", signerSet);
  }
  const heldUntil = field(record, "heldUntil");
  return {
    change: parseChange(field(record, "change")),
    signerSet: signerSet as SignerSetName,
    requestedAt: asNumber(field(record, "requestedAt"), "request time"),
    ownDueTime: asNumber(field(record, "ownDueTime"), "due time"),
    heldUntil: heldUntil === undefined || heldUntil === null ? undefined : asNumber(heldUntil, "hold end"),
    due: field(record, "due") === true,
  };
}

/**
 * A change as the node shows it: a field it leaves as it is is absent, and a recovery delay or a
 * guardian of `null` turns recovery off or removes the guardian.
 */
export function parseChange(value: unknown): ChangeView {
  const record = asRecord(value, "change");
  const has = (name: string) => field(record, name) !== undefined;
  const recovery = field(record, "recoveryDelaySeconds");
  const guardian = field(record, "guardian");
  return {
    keyHashes: has("keyHashes") ? hexList(field(record, "keyHashes"), "key hashes", MAX_KEYS) : null,
    threshold: has("threshold") ? asNumber(field(record, "threshold"), "threshold") : null,
    transferDelaySeconds: has("transferDelaySeconds")
      ? asNumber(field(record, "transferDelaySeconds"), "transfer delay")
      : null,
    ownerDelaySeconds: has("ownerDelaySeconds") ? asNumber(field(record, "ownerDelaySeconds"), "owner delay") : null,
    recoveryDelay: !has("recoveryDelaySeconds")
      ? null
      : recovery === null
        ? "never"
        : { after: asNumber(recovery, "recovery delay") },
    watchtowers: has("watchtowers") ? hexList(field(record, "watchtowers"), "watchtowers", MAX_WATCHTOWERS) : null,
    guardian: !has("guardian") ? null : guardian === null ? "clear" : { set: asHex(guardian, "guardian") },
  };
}

/** A definition as the node gives it, in the signer's shape. */
export function parseDefinition(value: unknown): DefinitionView {
  const record = asRecord(value, "definition");
  const recovery = field(record, "recoveryDelaySeconds");
  const guardian = field(record, "guardian");
  return {
    keyHashes: hexList(field(record, "keyHashes"), "key hashes", MAX_KEYS),
    threshold: asNumber(field(record, "threshold"), "threshold"),
    transferDelaySeconds: asNumber(field(record, "transferDelaySeconds"), "transfer delay"),
    ownerDelaySeconds: asNumber(field(record, "ownerDelaySeconds"), "owner delay"),
    recoveryDelaySeconds: recovery === null || recovery === undefined ? null : asNumber(recovery, "recovery delay"),
    watchtowers: hexList(field(record, "watchtowers"), "watchtowers", MAX_WATCHTOWERS),
    guardian: guardian === null || guardian === undefined ? null : asHex(guardian, "guardian"),
  };
}

function parseDelayed(value: unknown): DelayedStatus | undefined {
  if (value === undefined || value === null) {
    return undefined;
  }
  const record = asRecord(value, "delayed transfer");
  const reason = field(record, "reason");
  const blockHash = field(record, "blockHash");
  return {
    state: asName(field(record, "state"), ["waiting", "released", "dropped"] as const, "delayed transfer's state"),
    reason:
      reason === null || reason === undefined
        ? undefined
        : asName(reason, ["canceled", "insufficient_funds"] as const, "reason it was dropped"),
    releaseTime: asNumber(field(record, "releaseTime"), "release time"),
    blockHash: blockHash === null || blockHash === undefined ? undefined : asHex(blockHash, "block hash"),
  };
}

export function parseSubmit(value: unknown): SubmitOutcome {
  const record = asRecord(value, "submit answer");
  const where = String(field(record, "status") ?? "");
  if (where !== "pool" && where !== "waiting" && where !== "included") {
    throw new NodeApiError(-32603, `the node put the transaction in an unknown place: ${where}`, value);
  }
  return { kind: "accepted", hash: asHex(field(record, "hash"), "transaction hash"), where };
}

export function parseStatus(value: unknown): TxStatus {
  const record = asRecord(value, "status");
  const kind = String(field(record, "status") ?? "");
  switch (kind) {
    case "unknown":
    case "waiting":
      return { kind };
    case "pool":
      return { kind, priceBelowBase: field(record, "priceBelowBase") === true };
    case "included":
      return {
        kind,
        blockHash: asHex(field(record, "blockHash"), "block hash"),
        height: asNumber(field(record, "height"), "block height"),
        position: asNumber(field(record, "position"), "position"),
        depth: asNumber(field(record, "depth"), "depth"),
        ...withDelayed(parseDelayed(field(record, "delayed"))),
      };
    default:
      throw new NodeApiError(-32603, `unknown transaction status: ${kind}`, value);
  }
}

/** `{ delayed }` when there is one: an included status without one has no such key. */
function withDelayed(delayed: DelayedStatus | undefined): { delayed?: DelayedStatus } {
  return delayed === undefined ? {} : { delayed };
}

function parseTransfer(value: unknown): BlockTransfer {
  const record = asRecord(value, "transfer");
  return {
    recipient: asHex(field(record, "recipient"), "recipient"),
    amount: asDecimal(field(record, "amount"), "amount"),
  };
}

/** `value` as one of `names`, which are what the node may call `what`. */
function asName<Name extends string>(value: unknown, names: readonly Name[], what: string): Name {
  const name = names.find((each) => each === value);
  if (name === undefined) {
    throw new NodeApiError(-32603, `the node's ${what} is not one the wallet knows: ${String(value)}`, value);
  }
  return name;
}

/**
 * What a body does, and its transfers. The node gives `action` as an object of one field, the
 * action's name, which holds what the action carries. A node of before that form gives the
 * name alone, with the transfers beside it in `transfers`, and the wallet reads that too.
 */
function parseAction(record: Record<string, unknown>): { action: ActionName; transfers: unknown } {
  const given = field(record, "action");
  if (typeof given !== "object" || given === null) {
    return { action: asName(given, ACTION_NAMES, "action"), transfers: field(record, "transfers") ?? [] };
  }
  const [entry, ...others] = Object.entries(given);
  if (entry === undefined || others.length > 0) {
    throw new NodeApiError(-32603, "the node's action does not have exactly one field", given);
  }
  const action = asName(entry[0], ACTION_NAMES, "action");
  return { action, transfers: action === "transfers" ? entry[1] : [] };
}

/**
 * An action's body as spq_getBlock gives it: its sender, nonce, two prices and what it does, with
 * its transfers. A body missing a required field or carrying transfers in a non-payment is
 * malformed.
 */
export function parseBlockTx(value: unknown): BlockTx {
  const record = asRecord(value, "transaction");
  const { action, transfers } = parseAction(record);
  if (!Array.isArray(transfers)) {
    throw new NodeApiError(-32603, "the node's transfers are not a list", value);
  }
  if (action !== "transfers" && transfers.length > 0) {
    throw new NodeApiError(-32603, "the node's transfers are in a transaction that is not a payment", value);
  }
  const effect = field(record, "effect");
  const metadata = field(record, "metadata");
  return {
    hash: asHex(field(record, "hash"), "transaction hash"),
    sender: asHex(field(record, "sender"), "sender"),
    nonce: asNumber(field(record, "nonce"), "nonce"),
    price: asDecimal(field(record, "price"), "price"),
    priority: asDecimal(field(record, "priority"), "priority"),
    action,
    transfers: transfers.map(parseTransfer),
    delayed: effect === null || effect === undefined ? false : asName(effect, ["paid", "delayed"] as const, "transfer effect") === "delayed",
    ...(metadata === null || metadata === undefined ? {} : { metadata: asMetadata(metadata) }),
  };
}

/** A transaction's metadata as the node gives it: exactly 32 bytes of hex. */
function asMetadata(value: unknown): string {
  const metadata = asHex(value, "metadata");
  if (metadata.length !== 2 + 2 * DIGEST_BYTES) {
    throw new NodeApiError(-32603, `the node's metadata is not ${DIGEST_BYTES} bytes`, metadata);
  }
  return metadata;
}

/** One entry of a block's `releases`. */
function parseRelease(value: unknown): BlockRelease {
  const record = asRecord(value, "release");
  return {
    hash: asHex(field(record, "hash"), "released transaction hash"),
    sender: asHex(field(record, "sender"), "release sender"),
    outcome: asName(field(record, "outcome"), RELEASE_OUTCOMES, "release outcome"),
  };
}

export function parseBlock(value: unknown): BlockInfo {
  const record = asRecord(value, "block");
  const txHashes = field(record, "txHashes");
  if (!Array.isArray(txHashes)) {
    throw new NodeApiError(-32603, "the node's transaction hashes are not a list", value);
  }
  const transactions = field(record, "transactions");
  const releases = field(record, "releases");
  if (Array.isArray(releases) && releases.length > MAX_BLOCK_RELEASES) {
    throw new NodeApiError(-32603, `the node lists ${releases.length} releases, above the ${MAX_BLOCK_RELEASES} the wallet reads`, undefined);
  }
  return {
    hash: asHex(field(record, "hash"), "block hash"),
    height: asNumber(field(record, "height"), "block height"),
    parentHash: asHex(field(record, "parentHash"), "parent hash"),
    timestamp: asNumber(field(record, "timestamp"), "block timestamp"),
    gas: asNumber(field(record, "gas"), "block gas"),
    basePrice: asDecimal(field(record, "basePrice"), "base price"),
    rewardAddress: asHex(field(record, "rewardAddress"), "reward address"),
    txHashes: txHashes.map((hash) => asHex(hash, "transaction hash")),
    transactions: Array.isArray(transactions) ? transactions.map(parseBlockTx) : undefined,
    releases: Array.isArray(releases) ? releases.map(parseRelease) : undefined,
  };
}
