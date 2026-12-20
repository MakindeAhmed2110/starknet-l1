/**
 * The page's side of the signer worker: each call posts one request and resolves with the
 * worker's answer to it.
 */

import type { KeyRef } from "../accounts";
import {
  type ActionPreview,
  type ActionRequest,
  type KeyInfo,
  type PolicyView,
  type PreviewContext,
  type SignedAction,
  type SignedTransfer,
  type SignerRequest,
  type SignerResponse,
  type SigningKeys,
  type TransactionView,
  type TransferPreview,
  type TransferRequest,
  paymentAction,
} from "./protocol";

type Pending = { resolve: (value: unknown) => void; reject: (error: Error) => void };

/** Requests without their id, which the client assigns. */
type RequestBody = SignerRequest extends infer Request
  ? Request extends { id: number }
    ? Omit<Request, "id">
    : never
  : never;

export class SignerClient {
  private readonly worker: Worker;
  private readonly pending = new Map<number, Pending>();
  private nextId = 1;
  /** Why the worker can no longer answer, once it cannot: every later call fails with it. */
  private deadReason: string | undefined;

  constructor() {
    this.worker = new Worker(new URL("./signer.worker.ts", import.meta.url), { type: "module" });
    this.worker.onmessage = (event: MessageEvent<SignerResponse>) => {
      const response = event.data;
      const pending = this.pending.get(response.id);
      if (pending === undefined) {
        return;
      }
      this.pending.delete(response.id);
      if (response.ok) {
        pending.resolve(response.value);
      } else {
        pending.reject(new Error(response.error));
      }
    };
    // A worker that fails to load (its script missing from a deployment, say) never answers:
    // every pending call fails at once instead of waiting forever.
    // The worker handles its own errors, so an error here means it did not start: it is dead.
    this.worker.onerror = (event: ErrorEvent) => {
      event.preventDefault();
      this.die(`the signer did not load: ${event.message || "its script failed"}`);
    };
    // One message that could not be read leaves the worker able to answer the next.
    this.worker.onmessageerror = () => this.failAll("the signer's answer could not be read");
  }

  private failAll(reason: string): void {
    for (const pending of this.pending.values()) {
      pending.reject(new Error(reason));
    }
    this.pending.clear();
  }

  /** Loads the key `key` names into the worker, and says whose it is. */
  loadKey(key: KeyRef): Promise<KeyInfo> {
    return this.send({ op: "loadKey", key }) as Promise<KeyInfo>;
  }

  /**
   * The action `request` asks for, signed by each key of `signers` in its role. Its sender is
   * the request's, or else the account of `key`. With `approval`, a transaction a guardian in
   * another wallet signed for `request`, the keys add their signatures to that one.
   */
  signAction(key: KeyRef, request: ActionRequest, signers: SigningKeys, approval?: string): Promise<SignedAction> {
    return this.send({
      op: "signAction",
      key,
      request,
      signers,
      ...(approval === undefined ? {} : { approval }),
    }) as Promise<SignedAction>;
  }

  unsignedAction(key: KeyRef, request: ActionRequest): Promise<Pick<SignedAction, "raw" | "hash">> {
    return this.send({ op: "unsignedAction", key, request }) as Promise<Pick<SignedAction, "raw" | "hash">>;
  }

  /** Unsigned test bytes, only for drafts that fail the node's policy decoder. */
  encodeInvalidPolicy(request: ActionRequest) {
    return this.send({ op: "encodeInvalidPolicy", request }) as Promise<{ raw: string; expected: string }>;
  }

  /** The ledger's reason for refusing to construct this policy, or null if it can be encoded. */
  checkPolicy(policy: PolicyView): Promise<string | null> {
    return this.send({ op: "checkPolicy", policy }) as Promise<string | null>;
  }

  /** What `request` costs from the account of `key` in the state `context` describes. */
  previewAction(key: KeyRef, request: ActionRequest, context: PreviewContext): Promise<ActionPreview> {
    return this.send({ op: "previewAction", key, request, context }) as Promise<ActionPreview>;
  }

  /** A payment the key `key` signs alone, as the owner of its own account. */
  signTransfer(key: KeyRef, request: TransferRequest): Promise<SignedTransfer> {
    return this.signAction(key, paymentAction(request), { owners: [key], guardians: [] });
  }

  /**
   * What `request` costs the account of `key`, holding `balance`, in a block at `basePrice`,
   * where the recipients in `newRecipients` have no account record yet.
   */
  previewTransfer(
    key: KeyRef,
    request: TransferRequest,
    newRecipients: string[],
    basePrice: string,
    balance: string,
  ): Promise<TransferPreview> {
    return this.previewAction(key, paymentAction(request), { newRecipients, basePrice, balance });
  }

  decodeTransaction(raw: string, network: number): Promise<TransactionView> {
    return this.send({ op: "decodeTransaction", raw, network }) as Promise<TransactionView>;
  }

  /** How many random bytes a new key of `scheme` takes. */
  seedLength(scheme: string): Promise<number> {
    return this.send({ op: "seedLength", scheme }) as Promise<number>;
  }

  /** The most gas one block may use, as the node's `starknet-pq-ledger-core` defines it. */
  blockGasLimit(): Promise<number> {
    return this.send({ op: "blockGasLimit" }) as Promise<number>;
  }

  terminate(): void {
    this.die("the signer stopped");
  }

  private die(reason: string): void {
    this.deadReason ??= reason;
    this.worker.terminate();
    this.failAll(reason);
  }

  private send(body: RequestBody): Promise<unknown> {
    if (this.deadReason !== undefined) {
      return Promise.reject(new Error(this.deadReason));
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.worker.postMessage({ ...body, id } as SignerRequest);
    });
  }
}
