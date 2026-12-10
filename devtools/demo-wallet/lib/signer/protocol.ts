/**
 * The messages between the page and the signer worker, which runs `ledger_core` compiled to
 * WebAssembly off the main thread: an SLH-BLAKE2s-128s signature takes about a quarter of a
 * second, too long to block the page.
 */

import type { KeyRef } from "../accounts";

/** What the wallet asks to send, in the signer crate's `TransferRequest` shape. */
export interface TransferRequest {
  /** The id of the network the transaction is for, from spq_getNetwork: it is part of what is signed. */
  network: number;
  /** The nonce the sender is at. At 0 the transaction is the account's first and carries its declaration. */
  nonce: number;
  price: string;
  priority: string;
  transfers: { recipient: string; amount: string }[];
  /**
   * Whether a transfer may move nothing; absent means no. The node never includes such a
   * transaction, so the wallet sets it only to send one on purpose, with its checks off.
   */
  allowZeroAmounts?: boolean;
}

/** A key the worker now holds, with the account it signs for. */
export interface KeyInfo {
  /** The account's address: the address of its declaration, not of the key. */
  address: string;
  publicKey: string;
  scheme: string;
  /** How long deriving the key took, in milliseconds; 0 when the worker already held it. */
  loadMs: number;
}

/** A signed transfer, ready to submit (the signer crate's `SignedTransfer`). */
export interface SignedTransfer {
  hash: string;
  raw: string;
  bodyBytes: number;
  transactionBytes: number;
  /** How long the signature took, in milliseconds. */
  signingMs: number;
}

/** What a transfer costs (the signer crate's `TransferPreview`). */
export interface TransferPreview {
  bodyBytes: number;
  /**
   * The part of `gas` that declaring the account costs, for the account's first transaction,
   * which carries its declaration; `null` for a later one.
   */
  declarationGas: number | null;
  /** The gas where the recipients named as new have no record and every other one has. */
  gas: number;
  /** The least gas any state charges: every recipient has a record. */
  leastGas: number;
  /** The most gas any state charges: every distinct recipient is a new record. */
  maxGas: number;
  totalAmount: string;
  maxFee: string;
  feeAtBasePrice: string | null;
  burnedAtBasePrice: string | null;
  tipAtBasePrice: string | null;
  balanceAfter: string | null;
}

/** One signature of a decoded transaction (the signer crate's `SignerView`). */
export interface SignerView {
  scheme: string;
  publicKey: string;
  /** The key's hash: what an account's definition lists. */
  keyHash: string;
  signatureBytes: number;
}

/**
 * A definition's fields (the signer crate's `DefinitionView`): the keys and their threshold, the
 * three delays, the watchtowers and the guardian.
 */
export interface DefinitionView {
  keyHashes: string[];
  threshold: number;
  /** How long a transfer waits, in seconds; 0 for none. */
  transferDelaySeconds: number;
  /** How long a change the owner alone signs waits, in seconds. */
  ownerDelaySeconds: number;
  /** How long a change the guardian alone signs waits, in seconds; `null` for never. */
  recoveryDelaySeconds: number | null;
  watchtowers: string[];
  guardian: string | null;
}

/** The declaration an account's first action carries (the signer crate's `DeclarationView`). */
export interface DeclarationView {
  /** The address the declaration hashes to. */
  address: string;
  definition: DefinitionView;
  salt: string;
  declarationBytes: number;
}

/**
 * The fields a definition change sets (the signer crate's `ChangeView`); `null` is a field it
 * leaves as it is.
 */
export interface ChangeView {
  keyHashes: string[] | null;
  threshold: number | null;
  transferDelaySeconds: number | null;
  ownerDelaySeconds: number | null;
  /** The recovery delay it sets: `{ after: seconds }`, or `"never"`, which turns recovery off. */
  recoveryDelay: { after: number } | "never" | null;
  watchtowers: string[] | null;
  /** What it does to the guardian: `{ set: address }`, or `"clear"`. */
  guardian: { set: string } | "clear" | null;
}

/** A decoded action (the signer crate's `TransactionView`); `null` is what its action does not carry. */
export interface TransactionView {
  hash: string;
  version: number;
  network: number;
  sender: string;
  nonce: number;
  price: string;
  priority: string;
  /** Who signs: `owner`, `both` (the owner and the guardian) or `guardian`. */
  signerSet: "owner" | "both" | "guardian";
  action: "transfers" | "change_definition" | "alert";
  transfers: { recipient: string; amount: string }[];
  change: ChangeView | null;
  /** The level an alert sets, 0 to 3. */
  alertLevel: number | null;
  declaration: DeclarationView | null;
  /** The owner's signature; null for a recovery, which the guardian signs alone. */
  owner: SignerView | null;
  custody: SignerView | null;
  /** Whether the signatures are good as far as the transaction alone says. */
  signaturesVerify: boolean;
  bodyBytes: number;
  transactionBytes: number;
}

export type SignerRequest =
  | { id: number; op: "loadKey"; key: KeyRef }
  | { id: number; op: "signTransfer"; key: KeyRef; request: TransferRequest }
  | {
      id: number;
      op: "previewTransfer";
      key: KeyRef;
      request: TransferRequest;
      /** The recipients that have no account record yet: each costs gas to create. */
      newRecipients: string[];
      basePrice: string;
      balance: string;
    }
  | { id: number; op: "decodeTransaction"; raw: string }
  | { id: number; op: "seedLength"; scheme: string }
  | { id: number; op: "blockGasLimit" };

export type SignerResponse =
  | { id: number; ok: true; value: unknown }
  | { id: number; ok: false; error: string };
