/**
 * Amounts in base units, as the node API writes them: decimal strings of a u128. The wallet
 * computes with BigInt and never with JavaScript numbers, which are exact only up to 2^53.
 */

/** The largest amount the ledger holds, 2^128 - 1. */
export const MAX_AMOUNT = (1n << 128n) - 1n;

// Matches starknet_pq_ledger_core::UNIT_DECIMALS.
export const STRK_DECIMALS = 18;

export function formatCount(count: number | string): string {
  return count.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/** Exact STRK for inputs and displays with a separate unit label. */
export function formatStrkValue(amount: string | bigint): string {
  const digits = amount.toString().padStart(STRK_DECIMALS + 1, "0");
  const whole = formatCount(digits.slice(0, -STRK_DECIMALS));
  const fraction = digits.slice(-STRK_DECIMALS).replace(/0+$/, "");
  return fraction ? `${whole}.${fraction}` : whole;
}

export function formatAmount(amount: string | bigint): string {
  return `${formatStrkValue(amount)} STRK`;
}

export function formatDelta(delta: bigint): string {
  if (delta < 0n) return `−${formatAmount(-delta)}`;
  return delta === 0n ? formatAmount(delta) : `+${formatAmount(delta)}`;
}

/** Why a person's input is not an amount to send. */
export type AmountInputError = "empty" | "not-a-number" | "zero" | "too-large";

/** Convert decimal STRK to the integer string expected by the signer, without rounding. */
export function parseAmountInput(text: string, allowZero = false): { amount: string } | { error: AmountInputError } {
  const compact = text.trim();
  if (compact === "") {
    return { error: "empty" };
  }
  const [whole = "", fraction = ""] = compact.split(".", 2);
  if (!/^(?:\d+(?:[,_ ]\d{3})*(?:\.\d*)?|\.\d+)$/.test(compact) || fraction.length > STRK_DECIMALS) {
    return { error: "not-a-number" };
  }
  const digits = whole.replace(/[,_ ]/g, "").replace(/^0+/, "") + fraction.padEnd(STRK_DECIMALS, "0");
  if (digits.length > MAX_AMOUNT.toString().length) return { error: "too-large" };
  const value = BigInt(digits);
  if (!allowZero && value === 0n) {
    return { error: "zero" };
  }
  if (value > MAX_AMOUNT) {
    return { error: "too-large" };
  }
  return { amount: value.toString() };
}

/** The words the wallet shows for an amount input error. */
export function describeAmountInputError(error: AmountInputError): string {
  switch (error) {
    case "empty":
      return "Enter an amount.";
    case "not-a-number":
      return "Enter a STRK amount with up to 18 decimal places. Use a period for decimals.";
    case "zero":
      return "Send more than 0.";
    case "too-large":
      return "That is more than the ledger holds.";
  }
}

/**
 * The price per unit of gas the wallet offers at base price `nextBasePrice` (a decimal string):
 * twice the base price, with a minimum offer of 1.
 */
export function offeredPrice(nextBasePrice: string): string {
  return (BigInt(nextBasePrice) * 2n || 1n).toString();
}

/**
 * `offeredPrice` at base price `nextBasePrice`, or `priority` (a decimal string) where that is
 * higher: the node refuses a priority above the price (`PRIORITY_ABOVE_PRICE`), so a fault that
 * raises the priority past a cap raises the price with it.
 */
export function offeredPriceAtLeast(nextBasePrice: string, priority: string): string {
  const offered = BigInt(offeredPrice(nextBasePrice));
  const floor = BigInt(priority);
  return (offered > floor ? offered : floor).toString();
}
