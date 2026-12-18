import {
  type ActiveAccount,
  type Guardian,
  type KeyRef,
  type OwnAccount,
  type ReplacementKey,
  fundedKeyRef,
  keyName,
  usableReplacementKeys,
} from "./accounts";
import { followedAlertStep } from "./alerts";
import { schemeName } from "./networkSchemes.mjs";
import {
  type AccountState,
  type ActivePolicy,
  type NetworkInfo,
  type NodeApi,
  accountIn,
  WALLET_TX_VERSION,
} from "./nodeApi";
import { shortAddress } from "./recipient";
import { loadJson, networkKey, saveJson } from "./storage";
import type { ActionRequest, PolicyView, SignedAction, SignerView, TransactionView } from "./signer/protocol";
import type { SignerClient } from "./signer/signerClient";

export interface GuardianWallet {
  network: NetworkInfo;
  api: NodeApi;
  signer: SignerClient;
  resolve: (address: string, index?: number) => Promise<Guardian>;
}

function checkRole(policy: ActivePolicy) {
  if (policy.thresholdAsGuardian === null) throw new Error("This account has disabled guardian signing.");
  if (policy.thresholdAsGuardian !== 1) {
    throw new Error("This guardian requires multiple signatures. The demo wallet supports one guardian key.");
  }
}

function eligible(
  network: NetworkInfo,
  address: string,
  policy: ActivePolicy,
  key: Pick<SignerView, "scheme" | "publicKey" | "keyHash">,
) {
  if (!network.schemes.includes(key.scheme)) return false;
  if (policy.keys === null) return key.keyHash === address;
  // The devnet passes an empty unsafe-schemes list to LogicalKey::select. A later
  // slot cannot sign while an earlier enabled slot is selected.
  return policy.keys.some(({ slots }) => {
    const selected = slots.find((slot) => network.schemes.includes(schemeName(slot.schemeType) ?? ""));
    return selected && schemeName(selected.schemeType) === key.scheme && selected.publicKey === key.publicKey;
  });
}

/** A funded index is a hint. Verify the derived address, including after a reload or key rotation. */
export function guardianWallet(
  api: NodeApi,
  signer: SignerClient,
  network: NetworkInfo,
  numFunded: number,
  funded: ReadonlyMap<string, number>,
  own: OwnAccount[],
  replacements: ReplacementKey[],
): GuardianWallet {
  async function resolve(address: string, index?: number): Promise<Guardian> {
    const policy = (await api.account(address)).policyState.inForce;
    checkRole(policy);
    const storage = networkKey(network.networkId, network.genesisHash, "guardian-" + address);
    const guess = index ?? funded.get(address) ?? loadJson<number>(storage, -1);
    const account = own.find((a) => a.address === address);
    let label = account?.label ?? shortAddress(address);
    const keys: KeyRef[] = usableReplacementKeys(replacements)
      .filter((k) => k.address === address)
      .reverse()
      .map(({ scheme, seed }) => ({ kind: "seed", scheme, seed }));
    if (account) keys.push({ kind: "seed", scheme: account.scheme, seed: account.seed });
    if (Number.isSafeInteger(guess) && guess >= 0 && guess < numFunded) {
      const key = fundedKeyRef(network.networkId, network.schemes, guess);
      if ((await signer.loadKey(key)).address === address) {
        label = "Account " + guess;
        keys.push(key);
        if (index !== undefined) saveJson(storage, index);
      }
    }
    for (const key of keys) {
      const info = await signer.loadKey(key);
      if (eligible(network, address, policy, { ...info, keyHash: info.address })) return { address, label, key };
    }
    return { address, label, key: undefined };
  }
  return { network, api, signer, resolve };
}

// Share only the wire transaction and chain identifiers. No key references or wallet storage.
function downloadTransaction(
  network: NetworkInfo,
  tx: Pick<SignedAction, "hash" | "raw">,
  kind: "request" | "approval",
) {
  const json = JSON.stringify({ network: network.networkId, genesis: network.genesisHash, raw: tx.raw });
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([json], { type: "application/json" }));
  link.download = "guardian-" + kind + "-" + tx.hash.slice(2, 12) + ".json";
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
}

async function readTransaction({ signer, network }: GuardianWallet, file: File) {
  // Both files contain at most one SLH signature. The signer applies the ledger's exact cap.
  if (file.size > 256 * 1024) throw new Error("Guardian file is too large.");
  let data;
  try {
    data = JSON.parse(await file.text());
  } catch {
    throw new Error("Could not read the guardian file as JSON.");
  }
  if (typeof data?.raw !== "string" || data.raw.length % 2 !== 0 || !/^0x[0-9a-f]+$/.test(data.raw)) {
    throw new Error("Invalid guardian file.");
  }
  if (data.network !== network.networkId || data.genesis !== network.genesisHash) {
    throw new Error("This file belongs to a different network or devnet.");
  }
  const tx = await signer.decodeTransaction(data.raw, network.networkId);
  if (tx.version !== WALLET_TX_VERSION) throw new Error("Unsupported transaction version.");
  return { tx, raw: data.raw as string };
}

export interface SigningPlan {
  owner: ActiveAccount;
  guardian: Guardian | undefined;
  request: ActionRequest;
  external?: {
    download: () => Promise<string>;
    verify: (file: File) => Promise<string>;
  };
  sign: (approval?: string) => Promise<SignedAction>;
}

/** Capture the values being reviewed, even if the sender state later refreshes in place. */
function senderCheck(api: NodeApi, account: AccountState) {
  const { address, nonce } = account;
  const policy = JSON.stringify(account.policyState.inForce);
  return async () => {
    const latest = await api.account(address);
    if (latest.nonce !== nonce || JSON.stringify(latest.policyState.inForce) !== policy) {
      throw new Error("The sender’s nonce or policy changed. Start a new review.");
    }
  };
}

/** Keep the current authorizing rule and signer separate from a proposed guardian. */
export async function prepareSigning(
  { me, signer, guardians }: { me: ActiveAccount; signer: SignerClient; guardians?: GuardianWallet | undefined },
  mine: AccountState,
  request: ActionRequest,
): Promise<SigningPlan> {
  const owner = me;
  const mode = request.signingMode;
  if (mode === "owner")
    return { owner, guardian: undefined, request, sign: () => signer.signAction(me.key, request, undefined) };
  const policy = mine.policyState.inForce;
  const address = policy.guardian;
  if (!address || address !== me.guardian?.address) throw new Error("The guardian changed. Review the current policy.");
  const fresh = guardians && senderCheck(guardians.api, mine);
  const guardian = guardians ? await guardians.resolve(address) : me.guardian;
  const key = guardian.key;
  if (key) {
    return {
      owner,
      guardian,
      request,
      async sign() {
        await fresh?.();
        if (guardians) {
          const next = await guardians.resolve(address);
          if (!next.key || keyName(next.key) !== keyName(key))
            throw new Error("The guardian key changed. Review again.");
        }
        return mode === "both" ? signer.signAction(me.key, request, key) : signer.signAction(key, request);
      },
    };
  }
  if (!guardians) throw new Error("This wallet cannot sign with the required guardian.");
  const unsigned = await signer.unsignedAction(me.key, request);
  const verify = async (tx: TransactionView) => {
    const [signature] = tx.guardianSigners;
    if (
      tx.hash !== unsigned.hash ||
      tx.senderSigners.length ||
      tx.guardianSigners.length !== 1 ||
      !tx.signaturesVerify ||
      !signature
    )
      throw new Error("The approval does not sign this exact transaction.");
    const current = (await guardians.api.account(address)).policyState.inForce;
    checkRole(current);
    if (!eligible(guardians.network, address, current, signature))
      throw new Error("The signing key does not belong to the current guardian.");
    await fresh?.();
  };
  return {
    owner,
    guardian,
    request,
    external: {
      async download() {
        await fresh?.();
        downloadTransaction(guardians.network, unsigned, "request");
        return unsigned.hash;
      },
      async verify(file) {
        const { tx, raw } = await readTransaction(guardians, file);
        await verify(tx);
        return raw;
      },
    },
    async sign(approval) {
      if (!approval) throw new Error("Import the guardian’s approval first.");
      await verify(await signer.decodeTransaction(approval, guardians.network.networkId));
      return signer.signApproved(me.key, request, approval);
    },
  };
}

/** Decode the actual transaction before displaying it. Never trust descriptions from a file. */
export async function reviewRequest(wallet: GuardianWallet, file: File, me: ActiveAccount) {
  const { api, network, signer } = wallet;
  const { tx } = await readTransaction(wallet, file);
  if (tx.senderSigners.length || tx.guardianSigners.length || tx.tripletIndex === null || tx.action === "alert") {
    throw new Error("Choose an unsigned transfer or policy request.");
  }
  const account = await api.account(tx.sender);
  const fresh = senderCheck(api, account);
  const current = account.policyState.inForce;
  if (tx.action === "transfer" && account.policyState.pendingChange)
    throw new Error("A pending policy change blocks transfers.");
  if (account.nonce !== tx.nonce) throw new Error("This request has a stale or future nonce.");
  if (current.guardian !== me.address || !current.keys)
    throw new Error("Select the sender’s active guardian account first.");
  const before: PolicyView = { ...current, keys: current.keys };
  const tripletIndex = tx.tripletIndex;
  const row = (tx.action === "transfer" ? current.transferTriplets : current.changePolicyTriplets)[tripletIndex];
  if (!row?.guardianRequired || row.ownerThreshold > 1)
    throw new Error("This rule does not support guardian approval.");
  const request: ActionRequest = {
    network: network.networkId,
    nonce: tx.nonce,
    price: tx.price,
    priority: tx.priority,
    signingMode: row.ownerThreshold ? "both" : "guardian",
    sender: tx.sender,
    ...(tx.metadata === null ? {} : { metadata: tx.metadata }),
    action: tx.proposedPolicy
      ? { kind: "changePolicy", tripletIndex, proposedPolicy: tx.proposedPolicy }
      : { kind: "transfers", tripletIndex, transfers: tx.transfers },
  };
  const key = (await wallet.resolve(me.address)).key;
  if (!key) throw new Error("This wallet has no active key for the selected guardian.");
  const recipients = tx.transfers.map((t) => t.recipient);
  const states = recipients.length ? await api.accounts(recipients) : new Map();
  const newRecipients = recipients.filter((address) => !accountIn(states, address).exists);
  const alert = tx.action === "transfer" ? await followedAlertStep(api, account) : undefined;
  const preview = await signer.previewAction(key, request, {
    policy: before,
    basePrice: "0",
    balance: account.balance,
    newRecipients,
    ...(alert === undefined ? {} : { waits: true }),
  });
  const approval = { ...request, signingMode: "guardian" as const };
  if ((await signer.unsignedAction(key, approval)).hash !== tx.hash) throw new Error("Cannot reproduce this request.");
  return {
    tx,
    row,
    before,
    fee: preview.maxFee,
    waits: preview.waits,
    async approve() {
      await fresh();
      const active = await wallet.resolve(me.address);
      if (!active.key || keyName(active.key) !== keyName(key)) throw new Error("Guardian key changed. Review again.");
      const signed = await signer.signAction(key, approval);
      if (signed.hash !== tx.hash) throw new Error("The signature does not match the request.");
      downloadTransaction(network, signed, "approval");
    },
  };
}
