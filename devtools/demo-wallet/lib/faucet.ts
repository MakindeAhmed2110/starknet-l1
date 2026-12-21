/**
 * The devnet's faucet: one account the genesis funds, whose key every wallet derives, since a
 * devnet's funded keys come from public seeds. Mint is a transfer from the faucet to your own
 * account; no node change is needed for it.
 *
 * The faucet sends one transaction at a time, like any account: the pool holds one per account
 * and the next nonce waits for a block. Two people minting in one block collide, so Mint tries
 * again at the next block when the node's answer says the faucet is busy.
 */

import { STRK_DECIMALS } from "./amounts";
import type { SubmitOutcome } from "./nodeApi";

const first = 500;
const last = 511;

/** Demo keys are public fixtures. Only account zero and the simulator source at one start funded. */
export const DEMO_ACCOUNTS = {
  last,
  faucet: 0,
  pickable: Array.from({ length: last - first + 1 }, (_, offset) => first + offset),
};

/** What Mint sends when the person changes nothing: enough for thousands of transfers' fees. */
export const DEFAULT_MINT_AMOUNT = "1000000000";
/** The most one Mint sends, so one click cannot empty the faucet. */
export const MAX_MINT_AMOUNT = 1_000n * 10n ** BigInt(STRK_DECIMALS);
/** How many blocks Mint tries before it gives up on a busy faucet. */
export const MAX_MINT_ATTEMPTS = 5;

/**
 * The refusals that mean the faucet is busy rather than that the mint is wrong: its nonce moved
 * under the mint (NONCE_TOO_LOW, NONCE_TOO_HIGH), or the pool holds one of its transactions and the
 * mint does not outbid it (REPLACEMENT_UNDERPRICED).
 */
const BUSY_CODES = new Set(["NONCE_TOO_LOW", "NONCE_TOO_HIGH", "REPLACEMENT_UNDERPRICED"]);

/**
 * Whether `outcome` refuses a mint only because the faucet is busy: its nonce moved under the
 * mint, or the pool already holds one of its transactions. Such a mint is worth sending again at
 * the next block.
 */
export function isFaucetBusy(outcome: SubmitOutcome): boolean {
  if (outcome.kind !== "refused") {
    return false;
  }
  if (outcome.code !== undefined) {
    return BUSY_CODES.has(outcome.code);
  }
  return /nonce|pool|replace/i.test(outcome.reason);
}
