import { describe, expect, it } from "vitest";

import {
  EDGE_REFUSED,
  type AccountState,
  MAX_BLOCK_RELEASES,
  MAX_KEYS,
  MAX_NODE_TEXT,
  MAX_WATCHTOWERS,
  MAX_WHITELISTED_WATCHTOWERS,
  NodeApi,
  NodeApiError,
  accountIn,
  TIMED_OUT,
  parseAccount,
  parseBlock,
  parseBlockTx,
  parseChange,
  parseDefinition,
  parseNetwork,
  parseStatus,
  parseSubmit,
  parseTip,
} from "./nodeApi";

type SentCall = { id: number; method: string; params?: Record<string, unknown> };

/** A fetch that answers each JSON-RPC call in the batch with `answer(method, params)`. */
function nodeFetch(answer: (method: string, params: Record<string, unknown> | undefined) => unknown) {
  const batches: SentCall[][] = [];
  const urls: string[] = [];
  const fetchImpl = (async (url: string | URL | Request, init?: RequestInit) => {
    urls.push(String(url));
    const calls = JSON.parse(String(init?.body)) as SentCall[];
    batches.push(calls);
    const answers = calls.map((call) => ({ jsonrpc: "2.0", id: call.id, ...(answer(call.method, call.params) as object) }));
    return new Response(JSON.stringify(answers), { status: 200 });
  }) as typeof fetch;
  return { batches, urls, fetchImpl };
}

const hash = "0x" + "ab".repeat(32);
const endpoint = "https://node.test/v0";

describe("parsers, on the shapes docs/DEVNET.md lists", () => {
  it("read the network, with null for what a node does not know", () => {
    expect(
      parseNetwork({
        api_version: "0.2.0",
        network_id: 1,
        genesis_hash: hash,
        schemes: [2],
        tx_versions: [1],
        block_interval_secs: 60,
        max_future_timestamp_secs: 60,
        funded_accounts: 512,
        node_commit: "1697780",
        delay_params: { min_transfer_delay_seconds: 180, max_transfer_delay_seconds: 172_800 },
      }),
    ).toEqual({
      apiVersion: "0.2.0",
      networkId: 1,
      genesisHash: hash,
      schemes: ["SLH-BLAKE2s-128s"],
      txVersions: [1],
      blockIntervalSecs: 60,
      maxFutureTimestampSecs: 60,
      fundedAccounts: 512,
      nodeCommit: "1697780",
      transferDelays: { minSecs: 180, maxSecs: 172_800 },
    });
    // A node that reports no delays, or not both bounds in order, gives none.
    for (const delayParams of [undefined, null, [], { min_transfer_delay_seconds: 180 }, { min_transfer_delay_seconds: 3, max_transfer_delay_seconds: 2 }]) {
      const network = { network_id: 1, tx_versions: [1], schemes: [2], delay_params: delayParams };
      expect(parseNetwork(network).transferDelays).toBeUndefined();
    }
    const offDevnet = parseNetwork({
      network_id: 7,
      tx_versions: [1],
      schemes: [1],
      funded_accounts: null,
      node_commit: null,
    });
    expect(offDevnet.fundedAccounts).toBeUndefined();
    expect(offDevnet.nodeCommit).toBeUndefined();
  });

  it("requires enabled scheme IDs in wire order, even for one scheme", () => {
    const network = { network_id: 1, tx_versions: [1] };
    expect(parseNetwork({ ...network, schemes: [1, 2, 3, 4] }).schemes).toEqual([
      "SLH-DSA-SHA2-128s", "SLH-BLAKE2s-128s", "SLH-BLAKE2s-128f", "SLH-DSA-SHA2-128f",
    ]);
    for (const schemes of [undefined, [], [0], [2, 1], [1, 1], [1, 5], [1.5], ["2"]]) {
      expect(() => parseNetwork({ ...network, schemes, scheme: "SLH-BLAKE2s-128s" })).toThrow(/scheme IDs/);
    }
  });

  it("requires a strictly increasing list of one-byte transaction versions", () => {
    expect(() => parseNetwork({ network_id: 1 })).toThrow(/transaction versions/);
    const allVersions = Array.from({ length: 256 }, (_, index) => index);
    expect(parseNetwork({ network_id: 1, schemes: [2], tx_versions: allVersions }).txVersions).toEqual(allVersions);
    for (const versions of [1, null, ["1"], [-1], [1.5], [256], [1, 1], [2, 1], [...allVersions, 256]]) {
      expect(() => parseNetwork({ network_id: 1, tx_versions: versions })).toThrow(NodeApiError);
    }
  });

  it("read a tip", () => {
    expect(parseTip({ hash, height: 1234, timestamp: 1764750000, next_base_price: "25" })).toEqual({
      hash,
      height: 1234,
      timestamp: 1764750000,
      nextBasePrice: "25",
    });
  });

  it("read an account, with its transaction in the pool or none", () => {
    expect(
      parseAccount("0x01", {
        tip: { hash, height: 1234 },
        address: "0x01",
        exists: true,
        balance: "1000000",
        nonce: 7,
        pool_tx: hash,
      }),
    ).toEqual({ address: "0x01", exists: true, balance: "1000000", nonce: 7, poolTx: hash, tipHeight: 1234, tipHash: hash });
    expect(parseAccount("0x02", { exists: false, balance: "0", nonce: 0, pool_tx: null }).poolTx).toBeUndefined();
  });

  it("read a watchtower's alert, and none for an account that never raised one", () => {
    const account = { exists: true, balance: "5", nonce: 1, pool_tx: null };
    expect(parseAccount("0x01", { ...account, alert: { level: 2, raised_at: 1_000, expires_at: 1_600 } }).alert).toEqual({
      level: 2,
      raisedAt: 1_000,
      expiresAt: 1_600,
    });
    expect(parseAccount("0x01", { ...account, alert: null }).alert).toBeUndefined();
    expect(parseAccount("0x01", account).alert).toBeUndefined();
    expect(() => parseAccount("0x01", { ...account, alert: { level: "2", raised_at: 1_000, expires_at: 1_600 } })).toThrow(
      NodeApiError,
    );
  });

  it("refuse an account whose amounts are not decimal strings", () => {
    expect(() => parseAccount("0x01", { exists: true, balance: "1e15", nonce: 0 })).toThrow(NodeApiError);
    expect(() => parseAccount("0x01", { exists: true, balance: 1000, nonce: 0 })).toThrow(NodeApiError);
    expect(() => parseAccount("0x01", { exists: true, balance: "01", nonce: 0 })).toThrow(NodeApiError);
    expect(() => parseAccount("0x01", { exists: true, balance: "5", nonce: -1 })).toThrow(NodeApiError);
  });

  it("read each status, and only the places a submission can go", () => {
    expect(parseStatus({ tip: { hash, height: 1 }, status: "pool", price_below_base: true })).toEqual({
      kind: "pool",
      priceBelowBase: true,
    });
    expect(parseStatus({ status: "unknown" })).toEqual({ kind: "unknown" });
    expect(parseStatus({ status: "included", block_hash: hash, height: 1230, position: 3, depth: 5 })).toEqual({
      kind: "included",
      blockHash: hash,
      height: 1230,
      position: 3,
      depth: 5,
    });
    expect(() => parseStatus({ status: "teleported" })).toThrow(NodeApiError);
    expect(parseSubmit({ hash, status: "waiting" })).toEqual({ kind: "accepted", hash, where: "waiting" });
    expect(() => parseSubmit({ hash, status: "refused" })).toThrow(NodeApiError);
  });

  it("read the delayed transfer an included transaction requested: waiting, released or dropped", () => {
    const included = { status: "included", block_hash: hash, height: 1230, position: 3, depth: 5 };
    // One paid in its block: `delayed` is null, and the status has no such key.
    expect(parseStatus({ ...included, delayed: null })).not.toHaveProperty("delayed");
    expect(
      parseStatus({ ...included, delayed: { state: "waiting", reason: null, release_time: 1_796_972_178, block_hash: null } }),
    ).toEqual({
      kind: "included",
      blockHash: hash,
      height: 1230,
      position: 3,
      depth: 5,
      delayed: { state: "waiting", reason: undefined, releaseTime: 1_796_972_178, blockHash: undefined },
    });
    const released = parseStatus({
      ...included,
      delayed: { state: "released", reason: null, release_time: 1_796_972_178, block_hash: "0x" + "ab".repeat(32) },
    });
    expect(released.kind === "included" && released.delayed).toEqual({
      state: "released",
      reason: undefined,
      releaseTime: 1_796_972_178,
      blockHash: "0x" + "ab".repeat(32),
    });
    const dropped = parseStatus({
      ...included,
      delayed: { state: "dropped", reason: "insufficient_funds", release_time: 7, block_hash: "0x" + "ab".repeat(32) },
    });
    expect(dropped.kind === "included" && dropped.delayed && dropped.delayed.reason).toBe("insufficient_funds");
    expect(() => parseStatus({ ...included, delayed: { state: "lost", reason: null, release_time: 7, block_hash: null } })).toThrow(
      NodeApiError,
    );
    expect(() =>
      parseStatus({ ...included, delayed: { state: "dropped", reason: "bored", release_time: 7, block_hash: null } }),
    ).toThrow(NodeApiError);
  });

  it("read an account's config in force, and whether a pending change blocks its transfers", () => {
    const definition = {
      key_hashes: ["0x" + "0A".repeat(32)],
      threshold: 1,
      transfer_delay_seconds: 180,
      owner_delay_seconds: 180,
      recovery_delay_seconds: null,
      watchtowers: ["0x" + "04".repeat(32)],
      guardian: "0x" + "00".repeat(32),
    };
    const account = {
      exists: true,
      balance: "5",
      nonce: 3,
      pool_tx: null,
      config: { timestamp: 1, stored: definition, in_force: definition, cancel_count: 0, pending_change: null, transfers_blocked: true },
    };
    expect(parseAccount("0x01", account).config).toEqual({
      inForce: {
        keyHashes: ["0x" + "0a".repeat(32)],
        threshold: 1,
        transferDelaySeconds: 180,
        ownerDelaySeconds: 180,
        recoveryDelaySeconds: null,
        watchtowers: ["0x" + "04".repeat(32)],
        guardian: "0x" + "00".repeat(32),
      },
      timestamp: 1,
      cancelCount: 0,
      pendingChange: undefined,
      transfersBlocked: true,
    });
    expect(parseAccount("0x01", { ...account, config: null }).config).toBeUndefined();
    expect(
      parseAccount("0x01", { ...account, config: { ...account.config, in_force: { ...definition, recovery_delay_seconds: 600 } } })
        .config?.inForce.recoveryDelaySeconds,
    ).toBe(600);
    expect(() =>
      parseAccount("0x01", { ...account, config: { ...account.config, in_force: { ...definition, key_hashes: "0x0a" } } }),
    ).toThrow(NodeApiError);
    expect(() =>
      parseAccount("0x01", { ...account, config: { ...account.config, in_force: { ...definition, threshold: -1 } } }),
    ).toThrow(NodeApiError);
  });

  it("reads a pending change: the fields it sets, absent for one it leaves, null to turn off or remove", () => {
    const definition = {
      key_hashes: ["0x" + "0a".repeat(32)],
      threshold: 1,
      transfer_delay_seconds: 0,
      owner_delay_seconds: 0,
      recovery_delay_seconds: null,
      watchtowers: [],
      guardian: null,
    };
    const pending = {
      change: { owner_delay_seconds: 60, watchtowers: ["0x" + "04".repeat(32)], recovery_delay_seconds: null, guardian: null },
      signer_set: "owner",
      requested_at: 100,
      own_due_time: 164,
      held_until: null,
      due: false,
    };
    const config = (pending_change: unknown) => ({
      timestamp: 120,
      stored: definition,
      in_force: definition,
      cancel_count: 2,
      pending_change,
      transfers_blocked: true,
    });
    const account = { exists: true, balance: "5", nonce: 3, pool_tx: null, config: config(pending) };
    expect(parseAccount("0x01", account).config?.pendingChange).toEqual({
      change: {
        keyHashes: null,
        threshold: null,
        transferDelaySeconds: null,
        ownerDelaySeconds: 60,
        recoveryDelay: "never",
        watchtowers: ["0x" + "04".repeat(32)],
        guardian: "clear",
      },
      signerSet: "owner",
      requestedAt: 100,
      ownDueTime: 164,
      heldUntil: undefined,
      due: false,
    });
    expect(parseAccount("0x01", account).config?.cancelCount).toBe(2);
    // The trivial change sets nothing.
    expect(
      parseAccount("0x01", { ...account, config: config({ ...pending, change: {}, held_until: 200 }) }).config
        ?.pendingChange,
    ).toMatchObject({
      change: {
        keyHashes: null,
        threshold: null,
        transferDelaySeconds: null,
        ownerDelaySeconds: null,
        recoveryDelay: null,
        watchtowers: null,
        guardian: null,
      },
      heldUntil: 200,
    });
    expect(
      parseAccount("0x01", {
        ...account,
        config: config({ ...pending, change: { recovery_delay_seconds: 600, guardian: "0x" + "05".repeat(32) } }),
      }).config?.pendingChange?.change,
    ).toMatchObject({ recoveryDelay: { after: 600 }, guardian: { set: "0x" + "05".repeat(32) } });
    expect(() => parseAccount("0x01", { ...account, config: config({ ...pending, signer_set: "anyone" }) })).toThrow(
      NodeApiError,
    );
    expect(() =>
      parseAccount("0x01", { ...account, config: config({ ...pending, change: { watchtowers: "0x04" } }) }),
    ).toThrow(NodeApiError);
    // Hex of an odd number of digits is no whole number of bytes: the signer refuses it too.
    for (const change of [{ watchtowers: ["0x" + "04".repeat(31) + "0"] }, { guardian: "0x123" }]) {
      expect(() => parseAccount("0x01", { ...account, config: config({ ...pending, change }) })).toThrow(
        "is not a whole number of bytes",
      );
    }
  });

  it("reads the network's config-change rules, and none from a node that reports them partly", () => {
    const delayParams = {
      min_transfer_delay_seconds: 180,
      max_transfer_delay_seconds: 172_800,
      max_owner_delay_seconds: 172_800,
      max_recovery_delay_seconds: 604_800,
      alert_delays_seconds: [600, 3_600, 86_400],
      watchtowers: ["0x" + "AB".repeat(32)],
      max_config_change_tip: "10",
      max_alert_tip: "20",
    };
    const network = {
      api_version: "0.1.0",
      network_id: 1,
      tx_versions: [1],
      schemes: [2],
      delay_params: delayParams,
    };
    expect(parseNetwork(network).delayParams).toEqual({
      maxOwnerDelaySecs: 172_800,
      maxRecoveryDelaySecs: 604_800,
      alertDelaysSecs: [600, 3_600, 86_400],
      watchtowers: ["0x" + "ab".repeat(32)],
      maxConfigChangeTip: "10",
      maxAlertTip: "20",
    });
    expect(parseNetwork({ ...network, delay_params: { ...delayParams, watchtowers: "0xab" } }).delayParams).toBeUndefined();
    expect(parseNetwork({ ...network, delay_params: { ...delayParams, watchtowers: ["0xabc"] } }).delayParams).toBeUndefined();
    expect(parseNetwork({ ...network, delay_params: null }).delayParams).toBeUndefined();
    // A whitelist or alert delays longer than the ledger's are no rules at all.
    const tower = "0x" + "04".repeat(32);
    const whitelist = (length: number) => Array.from({ length }, () => tower);
    expect(
      parseNetwork({ ...network, delay_params: { ...delayParams, watchtowers: whitelist(MAX_WHITELISTED_WATCHTOWERS) } })
        .delayParams?.watchtowers,
    ).toHaveLength(MAX_WHITELISTED_WATCHTOWERS);
    expect(
      parseNetwork({ ...network, delay_params: { ...delayParams, watchtowers: whitelist(MAX_WHITELISTED_WATCHTOWERS + 1) } })
        .delayParams,
    ).toBeUndefined();
    expect(
      parseNetwork({ ...network, delay_params: { ...delayParams, alert_delays_seconds: [60, 120, 180, 240] } }).delayParams,
    ).toBeUndefined();
  });

  it("refuse a node's definition or hex value longer than the ledger's", () => {
    const keyHash = "0x" + "0a".repeat(32);
    const definition = {
      key_hashes: Array.from({ length: MAX_KEYS }, () => keyHash),
      threshold: 1,
      transfer_delay_seconds: 180,
      owner_delay_seconds: 180,
      recovery_delay_seconds: null,
      watchtowers: Array.from({ length: MAX_WATCHTOWERS }, () => keyHash),
      guardian: null,
    };
    // At the caps, the definition is read.
    expect(parseDefinition(definition).keyHashes).toHaveLength(MAX_KEYS);
    expect(parseDefinition(definition).watchtowers).toHaveLength(MAX_WATCHTOWERS);
    // One over either list's cap, or a hex value over 32 bytes, is refused.
    expect(() => parseDefinition({ ...definition, key_hashes: [...definition.key_hashes, keyHash] })).toThrow(
      "the node lists 9 key hashes, above the 8 it may",
    );
    expect(() => parseDefinition({ ...definition, watchtowers: [...definition.watchtowers, keyHash] })).toThrow(
      "the node lists 9 watchtowers, above the 8 it may",
    );
    expect(() => parseDefinition({ ...definition, guardian: keyHash + "00" })).toThrow(
      "the node's guardian is longer than 32 bytes",
    );
    expect(parseDefinition({ ...definition, guardian: keyHash }).guardian).toBe(keyHash);
    expect(() =>
      parseTip({ hash: "0x" + "ab".repeat(33), height: 1, timestamp: 1, next_base_price: "1" }),
    ).toThrow("the node's tip hash is longer than 32 bytes");
    // A pending change's lists have the definition's caps.
    expect(parseChange({ key_hashes: definition.key_hashes }).keyHashes).toHaveLength(MAX_KEYS);
    expect(() => parseChange({ key_hashes: [...definition.key_hashes, keyHash] })).toThrow(
      "the node lists 9 key hashes, above the 8 it may",
    );
    expect(() => parseChange({ watchtowers: [...definition.watchtowers, keyHash] })).toThrow(
      "the node lists 9 watchtowers, above the 8 it may",
    );
  });
});

describe("NodeApi", () => {
  it("posts to the endpoint, with params by name and none where a method takes none", async () => {
    const { batches, urls, fetchImpl } = nodeFetch((method) =>
      method === "spq_getTip"
        ? { result: { hash, height: 1, timestamp: 2, next_base_price: "1" } }
        : { result: { hash, status: "pool" } },
    );
    const api = new NodeApi(endpoint, fetchImpl);
    await api.tip();
    await api.submit("0xabcd");
    expect(urls).toEqual([endpoint, endpoint]);
    expect(batches[0]?.[0]).not.toHaveProperty("params");
    expect(batches[1]?.[0]).toMatchObject({ method: "spq_submitTransaction", params: { transaction: "0xabcd" } });
  });

  it("reads every account of a list in one batch", async () => {
    const { batches, fetchImpl } = nodeFetch((_method, params) =>
      params?.address === "0x02"
        ? { error: { code: -32602, message: "not an address" } }
        : { result: { exists: true, balance: "10", nonce: 1, pool_tx: null } },
    );
    const accounts = await new NodeApi(endpoint, fetchImpl).accounts(["0x01", "0x02"]);
    expect(batches).toHaveLength(1);
    expect(batches[0]?.map((call) => call.params)).toEqual([{ address: "0x01" }, { address: "0x02" }]);
    expect(accounts.get("0x01")).toEqual({
      address: "0x01",
      exists: true,
      balance: "10",
      nonce: 1,
      poolTx: undefined,
      tipHeight: undefined,
    });
    const failed = accounts.get("0x02");
    expect(failed).toBeInstanceOf(NodeApiError);
    expect((failed as NodeApiError).code).toBe(-32602);
  });

  it("takes a refusal as an answer, with its name and fields", async () => {
    const expired = nodeFetch(() => ({
      error: { code: 4, message: "NONCE_EXPIRED", data: { expected_nonce: 7 } },
    }));
    expect(await new NodeApi(endpoint, expired.fetchImpl).submit("0x00")).toEqual({
      kind: "refused",
      reason: "the account already used this nonce: its next is 7 (NONCE_EXPIRED)",
      code: "NONCE_EXPIRED",
      expectedNonce: 7,
    });
    const margin = nodeFetch(() => ({
      error: { code: 9, message: "MARGIN_NOT_MET", data: { pool_tx: hash } },
    }));
    expect(await new NodeApi(endpoint, margin.fetchImpl).submit("0x00")).toEqual({
      kind: "refused",
      reason: "the account already has a transaction in the pool, and this one does not outbid it (MARGIN_NOT_MET)",
      code: "MARGIN_NOT_MET",
      poolTx: hash,
    });
    const rule = nodeFetch(() => ({ error: { code: 11, message: "RULE_NOT_MET", data: { rule: "NotAKey" } } }));
    expect(await new NodeApi(endpoint, rule.fetchImpl).submit("0x00")).toEqual({
      kind: "refused",
      reason: "a rule of execution refuses it at the tip: NotAKey (RULE_NOT_MET)",
      code: "RULE_NOT_MET",
      rule: "NotAKey",
    });
    // No rule named is still a refusal.
    const ruleBare = nodeFetch(() => ({ error: { code: 11, message: "RULE_NOT_MET" } }));
    expect(await new NodeApi(endpoint, ruleBare.fetchImpl).submit("0x00")).toEqual({
      kind: "refused",
      reason: "a rule of execution refuses it at the tip (RULE_NOT_MET)",
      code: "RULE_NOT_MET",
    });
    // The account design's refusals, each with its code and the fields it names.
    const refusal = async (error: { code: number; message: string; data?: unknown }) =>
      new NodeApi(endpoint, nodeFetch(() => ({ error })).fetchImpl).submit("0x00");
    for (const [code, message] of [[14, "ARITHMETIC_OVERFLOW"], [15, "EMPTY_TRANSFER_LIST"], [16, "ZERO_TRANSFER_AMOUNT"]] as const) {
      expect(await refusal({ code, message })).toMatchObject({ kind: "refused", code: message });
    }
    expect(await refusal({ code: 31, message: "TRANSFER_BLOCKED" })).toEqual({
      kind: "refused",
      reason: "the account's pending config change is not due yet, and blocks its transfers until it is (TRANSFER_BLOCKED)",
      code: "TRANSFER_BLOCKED",
    });
    expect(await refusal({ code: 32, message: "CHANGE_WEAKER_THAN_PENDING", data: { pending_signer_set: "both" } })).toEqual({
      kind: "refused",
      reason: "a weaker signer set cannot replace the pending change, signed by both (CHANGE_WEAKER_THAN_PENDING)",
      code: "CHANGE_WEAKER_THAN_PENDING",
    });
    expect(await refusal({ code: 33, message: "CHANGE_INSIDE_SPACING", data: { spacing_end: 1796900000 } })).toEqual({
      kind: "refused",
      reason: "a change of the pending one's signer set must wait for the spacing to end, at 1796900000 (CHANGE_INSIDE_SPACING)",
      code: "CHANGE_INSIDE_SPACING",
    });
    expect(await refusal({ code: 35, message: "PRIORITY_ABOVE_CAP", data: { priority: "2000", cap: "1000" } })).toEqual({
      kind: "refused",
      reason: "the priority 2000 is above the network's cap of 1000 (PRIORITY_ABOVE_CAP)",
      code: "PRIORITY_ABOVE_CAP",
    });
    expect(await refusal({ code: 39, message: "ALERT_NOT_ABOVE_ACTIVE", data: { active_level: 2 } })).toEqual({
      kind: "refused",
      reason: "the alert is not above the active one, at level 2 (ALERT_NOT_ABOVE_ACTIVE)",
      code: "ALERT_NOT_ABOVE_ACTIVE",
    });
    // Code 12 is no longer one the node gives: an answer with it keeps the node's message.
    expect(await refusal({ code: 12, message: "SIGNED_BY_OTHER_KEYS" })).toEqual({
      kind: "refused",
      reason: "SIGNED_BY_OTHER_KEYS",
      code: undefined,
    });
    const unknownCode = nodeFetch(() => ({ error: { code: 77, message: "something new" } }));
    expect(await new NodeApi(endpoint, unknownCode.fetchImpl).submit("0x00")).toEqual({
      kind: "refused",
      reason: "something new",
      code: undefined,
    });
  });

  it("reads the node's own answers: a refusal's detail in data, and a params error's", async () => {
    const malformed = nodeFetch(() => ({
      error: { code: 1, message: "MALFORMED_TRANSACTION" },
    }));
    expect(await new NodeApi(endpoint, malformed.fetchImpl).submit("0x00")).toEqual({
      kind: "refused",
      reason: "the transaction does not decode (MALFORMED_TRANSACTION)",
      code: "MALFORMED_TRANSACTION",
    });
    const ahead = nodeFetch(() => ({ error: { code: 5, message: "NONCE_AHEAD", data: { expected_nonce: 3 } } }));
    expect(await new NodeApi(endpoint, ahead.fetchImpl).submit("0x00")).toEqual({
      kind: "refused",
      reason:
        "the nonce is ahead of the account's 3: an account has one transaction in flight at a time (NONCE_AHEAD)",
      code: "NONCE_AHEAD",
      expectedNonce: 3,
    });
    const badParams = nodeFetch(() => ({
      error: {
        code: -32602,
        message: "Invalid params",
        data: "character 0 after 0x is not a lowercase hex digit at line 1 column 80",
      },
    }));
    await expect(new NodeApi(endpoint, badParams.fetchImpl).account("0xEB")).rejects.toThrow(
      "Invalid params: character 0 after 0x is not a lowercase hex digit at line 1 column 80",
    );
  });

  it("maps a malformed result to that address alone", async () => {
    const { fetchImpl } = nodeFetch((_method, params) =>
      params?.address === "0x02"
        ? { result: { exists: true, balance: "1e15", nonce: 0 } }
        : { result: { exists: true, balance: "10", nonce: 1, pool_tx: null } },
    );
    const accounts = await new NodeApi(endpoint, fetchImpl).accounts(["0x01", "0x02", "0x03"]);
    expect((accounts.get("0x01") as { balance: string }).balance).toBe("10");
    expect(accounts.get("0x02")).toBeInstanceOf(NodeApiError);
    expect((accounts.get("0x02") as NodeApiError).message).toBe("the node's balance is not a decimal amount");
    expect((accounts.get("0x03") as { balance: string }).balance).toBe("10");
  });

  it("leaves out a status whose read failed or whose result is malformed", async () => {
    const other = "0x" + "cd".repeat(32);
    const third = "0x" + "ef".repeat(32);
    const { fetchImpl } = nodeFetch((_method, params) =>
      params?.hash === hash
        ? { error: { code: -32603, message: "busy" } }
        : params?.hash === other
          ? { result: { status: "included", height: "not a number" } }
          : { result: { status: "pool", price_below_base: false } },
    );
    const statuses = await new NodeApi(endpoint, fetchImpl).statuses([hash, other, third]);
    expect([...statuses.keys()]).toEqual([third]);
    expect(statuses.get(third)).toEqual({ kind: "pool", priceBelowBase: false });
  });

  it("reads the height of the block that released or dropped a delayed transfer, and none while it waits", async () => {
    const waiting = "0x" + "cd".repeat(32);
    const unread = "0x" + "ef".repeat(32);
    const releaseBlock = "0x" + "11".repeat(32);
    const missingBlock = "0x" + "12".repeat(32);
    const otherBlock = "0x" + "13".repeat(32);
    const malformedBlock = "0x" + "14".repeat(32);
    const misnamed = "0x" + "a1".repeat(32);
    const malformed = "0x" + "ba".repeat(32);
    const included = (delayed: unknown) => ({
      result: { status: "included", block_hash: "0x" + "22".repeat(32), height: 12, position: 0, depth: 20, delayed },
    });
    const { batches, fetchImpl } = nodeFetch((method, params) => {
      if (method === "spq_getBlock") {
        switch (params?.block_id) {
          case releaseBlock:
            return { result: { ...BLOCK_1, hash: releaseBlock, height: 30, transactions: undefined } };
          // An answer for another block than the one asked, and one that is not a block.
          case otherBlock:
            return { result: { ...BLOCK_1, height: 31, transactions: undefined } };
          case malformedBlock:
            return { result: { hash: malformedBlock, height: 32 } };
          default:
            return { error: { code: -32602, message: "unknown block" } };
        }
      }
      if (params?.hash === misnamed) {
        return included({ state: "released", reason: null, release_time: 1_000, block_hash: otherBlock });
      }
      if (params?.hash === malformed) {
        return included({ state: "released", reason: null, release_time: 1_000, block_hash: malformedBlock });
      }
      if (params?.hash === hash) {
        return included({ state: "released", reason: null, release_time: 1_000, block_hash: releaseBlock });
      }
      if (params?.hash === unread) {
        return included({ state: "dropped", reason: "canceled", release_time: 1_000, block_hash: missingBlock });
      }
      return included({ state: "waiting", reason: null, release_time: 1_000, block_hash: null });
    });
    const statuses = await new NodeApi(endpoint, fetchImpl).statuses([hash, waiting, unread, misnamed, malformed]);
    const delayedOf = (key: string) => {
      const status = statuses.get(key);
      return status?.kind === "included" ? status.delayed : undefined;
    };
    expect(delayedOf(hash)).toEqual({
      state: "released",
      reason: undefined,
      releaseTime: 1_000,
      blockHash: releaseBlock,
      blockHeight: 30,
    });
    expect(delayedOf(waiting)?.blockHeight).toBeUndefined();
    // A block the node does not answer for leaves the height unknown, and the status read.
    expect(delayedOf(unread)).toMatchObject({ state: "dropped", reason: "canceled", blockHash: missingBlock });
    expect(delayedOf(unread)?.blockHeight).toBeUndefined();
    // Nor does an answer that names another block, or is not a block.
    expect(delayedOf(misnamed)?.blockHeight).toBeUndefined();
    expect(delayedOf(malformed)?.blockHeight).toBeUndefined();
    // The blocks are read in a batch of their own, by hash and without bodies.
    expect(batches[1]).toEqual(
      [releaseBlock, missingBlock, otherBlock, malformedBlock].map((block_id) =>
        expect.objectContaining({ method: "spq_getBlock", params: { block_id, bodies: false } }),
      ),
    );
  });

  it("splits a long list into batches of at most 50 calls, keeping the order", async () => {
    const { batches, fetchImpl } = nodeFetch((_method, params) => ({
      result: { exists: true, balance: String(params?.address).slice(2), nonce: 0, pool_tx: null },
    }));
    const addresses = Array.from({ length: 120 }, (_, index) => `0x${index + 1}`);
    const accounts = await new NodeApi(endpoint, fetchImpl).accounts(addresses);
    expect(batches.map((batch) => batch.length)).toEqual([50, 50, 20]);
    expect([...accounts.values()].map((account) => (account as { balance: string }).balance)).toEqual(
      addresses.map((address) => address.slice(2)),
    );
  });

  it("throws the node's error for a single call", async () => {
    const { fetchImpl } = nodeFetch(() => ({ error: { code: -32601, message: "Method not found" } }));
    await expect(new NodeApi(endpoint, fetchImpl).tip()).rejects.toThrow("Method not found");
  });

  it("says when the endpoint refuses this network", async () => {
    const forbidden = (async () => new Response("Forbidden", { status: 403 })) as typeof fetch;
    await expect(new NodeApi(endpoint, forbidden).tip()).rejects.toThrow(
      "the node's endpoint refused this request (403): it may answer only some networks",
    );
  });

  it("maps an error with no id to every call of the batch", async () => {
    const fetchImpl = (async () =>
      new Response(JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "Parse error" } }), {
        status: 200,
      })) as typeof fetch;
    const api = new NodeApi(endpoint, fetchImpl);
    await expect(api.tip()).rejects.toThrow("Parse error");
    const statuses = await api.statuses([hash]);
    expect(statuses.size).toBe(0);
  });
  it("gives up on a node that does not answer in time", async () => {
    const hanging = ((_url: string | URL | Request, init?: RequestInit) =>
      new Promise<Response>((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => reject(init.signal?.reason));
      })) as typeof fetch;
    const api = new NodeApi(endpoint, hanging, 20);
    const failure = await api.tip().catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(NodeApiError);
    expect((failure as NodeApiError).code).toBe(TIMED_OUT);
    expect((failure as NodeApiError).message).toBe("the node did not answer within 0.02 s");
  });
});

describe("NodeApi.submitSigned", () => {
  const raw = "0xabcd";

  it("keeps the hash for confirmation when the node reports an internal error", async () => {
    const failed = nodeFetch(() => ({ error: { code: -32603, message: "Internal error" } }));
    expect(await new NodeApi(endpoint, failed.fetchImpl).submitSigned(raw, hash)).toEqual({
      kind: "unconfirmed",
      hash,
      reason: "Internal error",
    });
  });

  it("passes an acceptance and a refusal through", async () => {
    const accepted = nodeFetch(() => ({ result: { hash, status: "pool" } }));
    expect(await new NodeApi(endpoint, accepted.fetchImpl).submitSigned(raw, hash)).toEqual({
      kind: "accepted",
      hash,
      where: "pool",
    });
    const refused = nodeFetch(() => ({ error: { code: 7, message: "BALANCE_NOT_COVERED" } }));
    expect(await new NodeApi(endpoint, refused.fetchImpl).submitSigned(raw, hash)).toEqual({
      kind: "refused",
      reason: "the balance does not cover the most this transaction can cost (BALANCE_NOT_COVERED)",
      code: "BALANCE_NOT_COVERED",
    });
  });

  it("keeps at most MAX_NODE_TEXT characters of the node's error text", async () => {
    const longText = "x".repeat(10_000);
    // A malformed answer whose text goes into the error, kept as an unconfirmed outcome's reason.
    const unknownPlace = nodeFetch(() => ({ result: { hash, status: longText } }));
    const unconfirmed = await new NodeApi(endpoint, unknownPlace.fetchImpl).submitSigned(raw, hash);
    expect(unconfirmed).toEqual({
      kind: "unconfirmed",
      hash,
      reason: `${`the node put the transaction in an unknown place: ${longText}`.slice(0, MAX_NODE_TEXT)}…`,
    });
    const unknownCode = nodeFetch(() => ({ error: { code: 99, message: longText } }));
    expect(await new NodeApi(endpoint, unknownCode.fetchImpl).submitSigned(raw, hash)).toEqual({
      kind: "refused",
      reason: `${"x".repeat(MAX_NODE_TEXT)}…`,
    });
    const ruleNotMet = nodeFetch(() => ({ error: { code: 11, message: "RULE_NOT_MET", data: { rule: longText } } }));
    const outcome = await new NodeApi(endpoint, ruleNotMet.fetchImpl).submitSigned(raw, hash);
    expect(outcome.kind === "refused" && outcome.rule).toBe(`${"x".repeat(MAX_NODE_TEXT)}…`);
  });

  it("takes a lost answer as unconfirmed, since the node may hold the transaction", async () => {
    const lost = (async () => {
      throw new TypeError("Failed to fetch");
    }) as typeof fetch;
    expect(await new NodeApi(endpoint, lost).submitSigned(raw, hash)).toEqual({
      kind: "unconfirmed",
      hash,
      reason: "Failed to fetch",
    });
    const hanging = ((_url: string | URL | Request, init?: RequestInit) =>
      new Promise<Response>((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => reject(init.signal?.reason));
      })) as typeof fetch;
    expect(await new NodeApi(endpoint, hanging, 20).submitSigned(raw, hash)).toEqual({
      kind: "unconfirmed",
      hash,
      reason: "the node did not answer within 0.02 s",
    });
  });

  it("throws when the network refused the request before any node saw it", async () => {
    const forbidden = (async () => new Response("Forbidden", { status: 403 })) as typeof fetch;
    const failure = await new NodeApi(endpoint, forbidden).submitSigned(raw, hash).catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(NodeApiError);
    expect((failure as NodeApiError).code).toBe(EDGE_REFUSED);
  });
  it("takes an answer that names no request as unconfirmed, not as a refusal", async () => {
    const noId = (async () =>
      new Response(JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32603, message: "upstream timed out" } }), {
        status: 200,
      })) as typeof fetch;
    expect(await new NodeApi(endpoint, noId).submitSigned(raw, hash)).toEqual({
      kind: "unconfirmed",
      hash,
      reason: "upstream timed out",
    });
    const otherId = (async () =>
      new Response(JSON.stringify([{ jsonrpc: "2.0", id: 999, result: { hash, status: "pool" } }]), {
        status: 200,
      })) as typeof fetch;
    expect(await new NodeApi(endpoint, otherId).submitSigned(raw, hash)).toEqual({
      kind: "unconfirmed",
      hash,
      reason: "no answer to spq_submitTransaction",
    });
  });
});

describe("NodeApi.account", () => {
  it("reads one account, and throws the node's error for it", async () => {
    const { fetchImpl } = nodeFetch((_method, params) =>
      params?.address === "0x02"
        ? { error: { code: -32602, message: "not an address" } }
        : { result: { exists: true, balance: "10", nonce: 1, pool_tx: null } },
    );
    const api = new NodeApi(endpoint, fetchImpl);
    expect(await api.account("0x01")).toEqual({
      address: "0x01",
      exists: true,
      balance: "10",
      nonce: 1,
      poolTx: undefined,
      tipHeight: undefined,
    });
    const failure = await api.account("0x02").catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(NodeApiError);
    expect((failure as NodeApiError).message).toBe("not an address");
  });
});

/**
 * Block 1 of a local devnet of the action format, as spq-devnet answered it with bodies: the
 * first payment of a funded account.
 */
const PAYMENT = {
  hash: "0xf67dd043a92e26893edc8ccff945fd19fe68800732450cfca956b32209553a45",
  sender: "0xfb4339ff0ef353c21c54172a49d29729a6460a05c386211f3ca9c4be1f0d4aa9",
  nonce: 0,
  price: "2",
  priority: "1",
  action: {
    transfers: [{ recipient: "0xfd3c701871f975836fd8fcfa5567c515a3cf80557a9f14fb2331aa7de19feabc", amount: "10000000" }],
  },
  effect: "paid",
  release_time: null,
  metadata: null,
};

/**
 * A body as the wallet reads `body`, one as the node answers it: whether it waits, from its
 * effect, and its metadata if it carries some.
 */
function parsedTx(body: Record<string, unknown>): Record<string, unknown> {
  const { effect, release_time: _releaseTime, metadata, action, ...fields } = body;
  const [[name, carried] = []] = Object.entries(action as Record<string, unknown>);
  return {
    ...fields,
    action: name,
    transfers: name === "transfers" ? carried : [],
    delayed: effect === "delayed",
    ...(metadata === null ? {} : { metadata }),
  };
}

const BLOCK_1 = {
  hash: "0xf59f2339cdf0034575f2364b4a1fb3c9b030bbcd91f640b2674398e3684a8a31",
  height: 1,
  parent_hash: "0xb7ef3561cd8fd4e74b8469edfe95c1d090149e9866e9d454f21f84ebe608da93",
  timestamp: 1796841337,
  gas: 78408,
  base_price: "1",
  reward_address: "0x0000000000000000000000000000000000000000000000000000000000000001",
  tx_list_commitment: "0xc81dccc17ad39cd05e3b6b41b8a933dd8e56cfbe4bdcc2c5c36e83bd15858c3f",
  tx_hashes: [PAYMENT.hash],
  transactions: [PAYMENT],
};

describe("parseBlockTx", () => {
  it("reads a payment as the node answers it", () => {
    expect(parseBlockTx(PAYMENT)).toEqual(parsedTx(PAYMENT));
  });

  it("reads whether a payment's transfers wait for their release", () => {
    const waits = { ...PAYMENT, effect: "delayed", release_time: 1_796_841_600 };
    expect(parseBlockTx(waits).delayed).toBe(true);
    expect(parseBlockTx(PAYMENT).delayed).toBe(false);
    // A block off the current chain gives no effect, and an older node leaves it out.
    expect(parseBlockTx({ ...PAYMENT, effect: null }).delayed).toBe(false);
    expect(parseBlockTx({ ...PAYMENT, effect: undefined }).delayed).toBe(false);
    expect(() => parseBlockTx({ ...PAYMENT, effect: "later" })).toThrow(
      "the node's transfer effect is not one the wallet knows: later",
    );
  });

  it("reads a transaction's metadata, and none for one that carries none", () => {
    const metadata = "0x404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f";
    expect(parseBlockTx({ ...PAYMENT, metadata })).toEqual({ ...parsedTx(PAYMENT), metadata });
    // None is `null`; a node of before the field leaves it out.
    expect("metadata" in parseBlockTx(PAYMENT)).toBe(false);
    expect("metadata" in parseBlockTx({ ...PAYMENT, metadata: undefined })).toBe(false);
    // 32 zero bytes are metadata, not none.
    const zeros = `0x${"00".repeat(32)}`;
    expect(parseBlockTx({ ...PAYMENT, metadata: zeros }).metadata).toBe(zeros);
    // Any action carries it.
    const alert = { ...PAYMENT, action: { alert: 2 }, effect: null, metadata };
    expect(parseBlockTx(alert).metadata).toBe(metadata);
    // It is 32 bytes of hex: 31 and 33 are refused, and so is what is not hex.
    expect(() => parseBlockTx({ ...PAYMENT, metadata: metadata.slice(0, -2) })).toThrow(
      "the node's metadata is not 32 bytes",
    );
    expect(() => parseBlockTx({ ...PAYMENT, metadata: `${metadata}60` })).toThrow(
      "the node's metadata is longer than 32 bytes",
    );
    expect(() => parseBlockTx({ ...PAYMENT, metadata: "0x" })).toThrow("the node's metadata is not 32 bytes");
    expect(() => parseBlockTx({ ...PAYMENT, metadata: 7 })).toThrow("the node's metadata is not 0x hex");
  });

  it("reads an action that is not a payment, which has no transfers", () => {
    const alert = { ...PAYMENT, action: { alert: 2 }, effect: null };
    expect(parseBlockTx(alert)).toEqual(parsedTx(alert));
    const change = { ...PAYMENT, action: { change_definition: { threshold: 2 } }, effect: null };
    expect(parseBlockTx(change)).toEqual(parsedTx(change));
  });

  it("reads the body of a node of before the nested action: its name, with the transfers beside it", () => {
    const { transfers } = PAYMENT.action;
    expect(parseBlockTx({ ...PAYMENT, action: "transfers", transfers })).toEqual(parsedTx(PAYMENT));
    const alert = { ...PAYMENT, action: { alert: 2 }, effect: null };
    expect(parseBlockTx({ ...alert, action: "alert", transfers: [] })).toEqual(parsedTx(alert));
    // The empty transfers may be left out.
    expect(parseBlockTx({ ...alert, action: "alert" })).toEqual(parsedTx(alert));
  });

  it("refuses an action it does not know", () => {
    expect(() => parseBlockTx({ ...PAYMENT, action: { stake: 1 } })).toThrow(
      "the node's action is not one the wallet knows: stake",
    );
    expect(() => parseBlockTx({ ...PAYMENT, action: "stake" })).toThrow(
      "the node's action is not one the wallet knows: stake",
    );
    expect(() => parseBlockTx({ ...PAYMENT, action: null })).toThrow(
      "the node's action is not one the wallet knows: null",
    );
    // An action is one field: none and two are refused.
    for (const action of [{}, { alert: 2, transfers: [] }]) {
      expect(() => parseBlockTx({ ...PAYMENT, action })).toThrow("the node's action does not have exactly one field");
    }
  });

  it("refuses a body that lacks a field or whose fields are malformed", () => {
    expect(() => parseBlockTx({ ...PAYMENT, sender: null })).toThrow("the node's sender is not 0x hex");
    expect(() => parseBlockTx({ ...PAYMENT, nonce: null })).toThrow("the node's nonce is not a whole number");
    expect(() => parseBlockTx({ ...PAYMENT, price: null })).toThrow("the node's price is not a decimal amount");
    expect(() => parseBlockTx({ ...PAYMENT, priority: "1.5" })).toThrow("the node's priority is not a decimal amount");
    // The largest u128 is accepted; one more, of the same 39 digits, and a 40-digit value are refused.
    const largestU128 = (2n ** 128n - 1n).toString();
    expect(parseBlockTx({ ...PAYMENT, price: largestU128 }).price).toBe(largestU128);
    for (const tooLarge of [(2n ** 128n).toString(), `${largestU128}0`]) {
      expect(() => parseBlockTx({ ...PAYMENT, price: tooLarge })).toThrow("the node's price is not a decimal amount");
    }
    expect(() => parseBlockTx({ ...PAYMENT, action: "alert", transfers: PAYMENT.action.transfers })).toThrow(
      "the node's transfers are in a transaction that is not a payment",
    );
    expect(() => parseBlockTx({ ...PAYMENT, action: { transfers: "none" } })).toThrow(
      "the node's transfers are not a list",
    );
  });
});

describe("NodeApi.blocks", () => {
  it("reads a block with its bodies, as the node answers it", () => {
    expect(parseBlock(BLOCK_1)).toEqual({
      hash: BLOCK_1.hash,
      height: 1,
      parentHash: BLOCK_1.parent_hash,
      timestamp: 1796841337,
      // The payment's 58,408 and 20,000 for its recipient's new record.
      gas: 78_408,
      basePrice: "1",
      rewardAddress: BLOCK_1.reward_address,
      txHashes: BLOCK_1.tx_hashes,
      transactions: [parsedTx(PAYMENT)],
      // Not asked for.
      releases: undefined,
    });
    // One body that is malformed fails the block's read.
    expect(() => parseBlock({ ...BLOCK_1, transactions: [{ ...PAYMENT, action: { vote: 1 } }] })).toThrow(
      "the node's action is not one the wallet knows: vote",
    );
    // Without bodies, and with bodies the node does not hold.
    expect(parseBlock({ ...BLOCK_1, transactions: undefined }).transactions).toBeUndefined();
    expect(parseBlock({ ...BLOCK_1, transactions: null }).transactions).toBeUndefined();
    expect(() => parseBlock({ ...BLOCK_1, tx_hashes: "0x01" })).toThrow("the node's transaction hashes are not a list");
  });

  it("reads a block's releases, each with its transaction, sender and outcome", () => {
    const release = (outcome: string) => ({
      hash: PAYMENT.hash,
      sender: PAYMENT.sender,
      outcome,
      reason: outcome === "dropped" ? "canceled" : null,
      release_time: outcome === "rescheduled" ? 1_796_841_900 : null,
    });
    const releases = ["released", "rescheduled", "dropped"].map(release);
    expect(parseBlock({ ...BLOCK_1, releases }).releases).toEqual(
      ["released", "rescheduled", "dropped"].map((outcome) => ({ hash: PAYMENT.hash, sender: PAYMENT.sender, outcome })),
    );
    // A block off the current chain has no list.
    expect(parseBlock({ ...BLOCK_1, releases: null }).releases).toBeUndefined();
    expect(() => parseBlock({ ...BLOCK_1, releases: [release("kept")] })).toThrow(
      "the node's release outcome is not one the wallet knows: kept",
    );
    expect(() => parseBlock({ ...BLOCK_1, releases: [{ ...release("released"), sender: "0x" + "12".repeat(40) }] })).toThrow(
      "the node's release sender is longer than 32 bytes",
    );
    // A list longer than any block's release gas pays for is refused before its entries are read.
    expect(() =>
      parseBlock({ ...BLOCK_1, releases: Array.from({ length: MAX_BLOCK_RELEASES + 1 }, () => null) }),
    ).toThrow(`the node lists ${MAX_BLOCK_RELEASES + 1} releases, above the ${MAX_BLOCK_RELEASES} the wallet reads`);
  });

  it("asks for each height by name in one batch, and tells a missing block from a failed read", async () => {
    const { batches, fetchImpl } = nodeFetch((_method, params) => {
      switch (params?.block_id) {
        case 1:
          return { result: BLOCK_1 };
        case 2:
          return { result: null };
        case 3:
          return { error: { code: -32603, message: "Internal error" } };
        default:
          // An answer for another height than the one asked.
          return { result: BLOCK_1 };
      }
    });
    const reads = await new NodeApi(endpoint, fetchImpl).blocks([1, 2, 3, 4], true);
    expect(batches).toHaveLength(1);
    expect(batches[0]?.map((call) => call.params)).toEqual([
      { block_id: 1, bodies: true, releases: true },
      { block_id: 2, bodies: true, releases: true },
      { block_id: 3, bodies: true, releases: true },
      { block_id: 4, bodies: true, releases: true },
    ]);
    expect([...reads.blocks.keys()]).toEqual([1]);
    expect(reads.blocks.get(1)?.hash).toBe(BLOCK_1.hash);
    // A null answer is a block the node does not have; an error or another height is a failed read.
    expect(reads.missing).toEqual([2]);
    expect(reads.failed).toEqual([3, 4]);
    expect(reads.problem).toBe("block 3: Internal error");
  });
});

describe("accountIn", () => {
  it("gives the state read for an address, and throws for one the node erred on or left out", () => {
    const state = { balance: "5" } as AccountState;
    const refusal = new NodeApiError(-32602, "INVALID_PARAMS", undefined);
    const states = new Map<string, AccountState | NodeApiError>([
      ["0x01", state],
      ["0x02", refusal],
    ]);
    expect(accountIn(states, "0x01")).toBe(state);
    expect(() => accountIn(states, "0x02")).toThrow(refusal);
    expect(() => accountIn(states, "0x03")).toThrow("the node answered no result");
  });
});
