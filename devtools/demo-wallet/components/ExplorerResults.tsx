import { useEffect, useState, type ReactNode } from "react";

import { levelText } from "@/lib/alerts";
import { formatAmount } from "@/lib/amounts";
import type { WatchedEntry } from "@/lib/cast";
import { txKindLabel } from "@/lib/chain";
import { errorText } from "@/lib/errorText";
import type { AccountState, BlockInfo, BlockTx, NodeApi, TxStatus } from "@/lib/nodeApi";
import { comparePolicies, describeRule, ownersText } from "@/lib/policyChange";
import { shortAddress } from "@/lib/recipient";
import { utcTime } from "@/lib/sentLog";

import { Countdown } from "./Countdown";
import { BlockLink, ExplorerLink } from "./ExplorerLink";
import { CopyChip, CopyFull } from "./Copy";
import { Icon } from "./Icons";
import { Change, PublicKeys, RuleChange } from "./PolicyComparison";

export type TransactionTarget = { kind: "Transaction"; hash: string };
export type AccountTarget = { kind: "Account" } & WatchedEntry;
type SearchTarget = TransactionTarget | AccountTarget;

type AccountRead = { kind: "Account"; account: AccountState; index: number | undefined };
type TransactionRead = { kind: "Transaction"; hash: string; headHeight: number; status: TxStatus };
type Result = AccountRead | TransactionRead | { kind: "error"; message: string };

/** Refresh on a new head, including a replacement at the same height. Only the active query can publish a result. */
export function useExplorerResult(
  api: Pick<NodeApi, "transactionStatus" | "account">,
  target: SearchTarget | undefined,
  headHash: string | undefined
) {
  const [read, setRead] = useState<{ target: SearchTarget; result: Result }>();
  useEffect(() => {
    if (!target) {
      setRead(undefined);
      return;
    }
    let live = true;
    async function lookup(query: SearchTarget): Promise<Result> {
      if (query.kind === "Account") {
        return { kind: query.kind, index: query.index, account: await api.account(query.address) };
      }
      return { ...query, ...(await api.transactionStatus(query.hash)) };
    }
    lookup(target).then(
      (result) => {
        if (live) setRead({ target, result });
      },
      (error) => {
        if (live) setRead({ target, result: { kind: "error", message: errorText(error) } });
      }
    );
    return () => {
      live = false;
    };
  }, [api, target, headHash]);
  return read && read.target === target ? read.result : undefined;
}

export function Facts({ pairs }: { pairs: [string, ReactNode][] }) {
  return (
    <dl className="detail-list">
      {pairs.map(([label, value]) => (
        <div key={label}>
          <dt>{label}</dt>
          <dd>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

export function transactionTerms(tx: BlockTx): [string, ReactNode][] {
  return [
    ["Nonce", tx.nonce],
    ["Max price", formatAmount(tx.price)],
    ["Priority", formatAmount(tx.priority)],
  ];
}

interface Navigation {
  now: number;
  labelOf: (address: string) => string;
  showAccount: (entry: WatchedEntry) => void;
}

type TransactionProps = TransactionRead &
  Navigation & {
    api: Pick<NodeApi, "blockByHash">;
    held: ReadonlyMap<number, BlockInfo>;
    choose: (block: BlockInfo | number) => void;
  };

export function TransactionResult(props: TransactionProps) {
  const { hash, status, headHeight } = props;
  if (status.kind === "absent") {
    return (
      <section className="inspector result" aria-label="Transaction status" aria-live="polite">
        <ResultTitle title="Transaction" pill="Not included" tone="can" headHeight={headHeight} value={hash} />
        <div className="result-section">
          <h3>No inclusion on this chain</h3>
          <p className="hint">The node can’t tell whether this transaction is pending or unknown.</p>
        </div>
      </section>
    );
  }
  return <Included key={status.blockHash} {...props} status={status} />;
}

export function AccountResult({ account, index, ...navigation }: AccountRead & Navigation) {
  const { address, headHeight, balance, nonce, policyState, alert } = account;
  const { inForce, pendingChange } = policyState;
  const [showPending, setShowPending] = useState(false);
  const proposal = showPending ? pendingChange : undefined;
  const policy = proposal?.proposedPolicy ?? inForce;
  const { ruleRows, keysChanged, guardianChanged, removed, added } = comparePolicies(inForce, policy);
  const name = index === undefined ? navigation.labelOf(address) : "Account " + index;
  const guardian = (value: string | null) => (value ? <AccountLink {...navigation} address={value} /> : "None");
  const thresholds = (field: "thresholdAsGuardian" | "thresholdAsWatcher") =>
    inForce[field] === policy[field] ? (
      ownersText(policy[field])
    ) : (
      <Change previous={ownersText(inForce[field])} next={ownersText(policy[field])} />
    );

  return (
    <section className="inspector result" aria-label="Account information" aria-live="polite">
      <ResultTitle
        title={name === shortAddress(address) ? "Account" : name}
        value={address}
        headHeight={headHeight}
        pill={pendingChange && "Change pending"}
        tone="wait"
        account
      />
      {!account.exists ? (
        <p className="note">No account recorded at this address.</p>
      ) : (
        <>
          <div className="account-totals num">
            <div>
              <span>Balance</span>
              <strong>{formatAmount(balance)}</strong>
            </div>
            <div>
              <span>Nonce</span>
              <strong>{nonce}</strong>
            </div>
          </div>
          <div className="tab-row" role="group" aria-label="Account policy">
            <button aria-pressed={!proposal} onClick={() => setShowPending(false)}>
              Current policy
            </button>
            {pendingChange && (
              <button aria-pressed={!!proposal} onClick={() => setShowPending(true)}>
                Pending policy
              </button>
            )}
          </div>
          <div className="policy-rows policy-review">
            {proposal && (
              <div className="hint pending-msg">
                <Icon name="clock" size={15} />
                <Countdown event="activation" at={proposal.expectedActivationAt} now={navigation.now} />
                <span>{dateTime(proposal.expectedActivationAt)}</span>
              </div>
            )}
            <Facts
              pairs={[
                ...ruleRows.map(({ label, previous, next, changed, movedFrom }): [string, ReactNode] => [
                  label,
                  changed ? <RuleChange previous={previous} next={next} movedFrom={movedFrom} /> : describeRule(next!),
                ]),
                [
                  "Guardian",
                  !guardianChanged ? (
                    guardian(policy.guardian)
                  ) : (
                    <Change previous={guardian(inForce.guardian)} next={guardian(policy.guardian)} />
                  ),
                ],
                [
                  "Watchtowers",
                  !policy.watchers.length && !removed.length ? (
                    "None"
                  ) : (
                    <span className="parties">
                      {[...removed, ...policy.watchers].map((watcher) => {
                        const change = removed.includes(watcher) ? "minus" : added.includes(watcher) ? "plus" : "";
                        return (
                          <span key={watcher} className={change && change + " token"}>
                            {change && (change === "minus" ? "− " : "+ ")}
                            <AccountLink {...navigation} address={watcher} />
                          </span>
                        );
                      })}
                    </span>
                  ),
                ],
              ]}
            />
          </div>
          <details
            key={String(!!proposal)}
            className="result-section policy-review"
            open={keysChanged || (!!proposal && !inForce.keys)}
          >
            <summary>
              <span>
                <Icon name="key" size={16} />
                {keysChanged ? "Signing key change" : "Signing keys"}
              </span>
              <Icon name="down" />
            </summary>
            {!inForce.keys && <p className="hint">The node has no public key for the original policy.</p>}
            {keysChanged && inForce.keys && <PublicKeys keys={inForce.keys} side="Current" compareWith={policy.keys ?? undefined} />}
            {policy.keys && (
              <PublicKeys keys={policy.keys} side={proposal ? "Proposed" : "Current"} highlight={!!keysChanged}
                compareWith={inForce.keys ?? undefined} showRetained />
            )}
          </details>
          <details className="result-section policy-review">
            <summary>
              Signing thresholds and alerts
              <Icon name="down" />
            </summary>
            <Facts
              pairs={[
                ["Guardian signing", thresholds("thresholdAsGuardian")],
                ["Alert signing", thresholds("thresholdAsWatcher")],
                ["Current alert", alert ? levelText(alert.level) + " since " + dateTime(alert.levelSetAt) : "None"],
              ]}
            />
          </details>
        </>
      )}
    </section>
  );
}

type Inclusion = Extract<TxStatus, { kind: "included" }>;

/** Status stands on its own. Fetch the body only if the exact inclusion block is missing from the wallet. */
function Included({
  hash,
  status,
  headHeight,
  api,
  held,
  choose,
  ...navigation
}: TransactionProps & { status: Inclusion }) {
  const { blockHash, height, position, depth, delayed } = status;
  const cached = held.get(height);
  const known = cached?.hash === blockHash ? cached : undefined;
  const [lookup, setLookup] = useState<BlockInfo | string>();
  const block = known ?? (typeof lookup === "object" ? lookup : undefined);

  // Retry failed reads on each fresh status, but reuse a successful read for this block hash.
  useEffect(() => {
    if (block) return;
    let live = true;
    api.blockByHash(status.blockHash).then(
      (result) => {
        if (live) setLookup(result ?? "The inclusion block is unavailable.");
      },
      (error) => {
        if (live) setLookup(errorText(error));
      }
    );
    return () => {
      live = false;
    };
  }, [api, block, status]);

  const matches = block?.height === height && block.txHashes[position] === hash;
  const tx = matches ? block.transactions?.[position] : undefined;
  const waiting = delayed?.state === "waiting";
  const dropped = delayed?.state === "dropped";
  const payment = waiting
    ? "Waiting for release"
    : dropped
      ? "Dropped"
      : delayed
        ? "Released"
        : tx?.effect === "paid" && tx.transfers.length
          ? "Paid"
          : undefined;
  const paymentRows: [string, ReactNode][] = [];
  if (waiting) paymentRows.push(["Earliest release", dateTime(delayed.releaseAt)]);
  if (dropped) paymentRows.push(["Reason", delayed.reason === "canceled" ? "Canceled" : "Insufficient funds"]);
  if (delayed?.blockHeight !== undefined) {
    const releaseHeight = delayed.blockHeight;
    paymentRows.push([
      dropped ? "Dropped in" : "Released in",
      <Link onClick={() => choose(releaseHeight)}>Block {releaseHeight}</Link>,
    ]);
  }
  if (tx) {
    paymentRows.push(["From", <AccountLink {...navigation} address={tx.sender} />]);
    tx.transfers.forEach(({ recipient, amount }, index) => {
      paymentRows.push([
        tx.transfers.length === 1 ? "To" : "To " + (index + 1),
        <span className="parties">
          <AccountLink {...navigation} address={recipient} />
          <strong>{formatAmount(amount)}</strong>
        </span>,
      ]);
    });
  }

  const details = tx ? transactionTerms(tx) : [];
  if (tx?.metadata) details.push(["Metadata", <CopyChip what="metadata" value={tx.metadata} />]);
  details.push(["Block hash", <CopyChip explore="block" what="block hash" value={blockHash} />]);
  const title = tx ? (txKindLabel(tx) ?? "Transfer") : delayed ? "Transfer" : "Transaction";
  return (
    <section className="inspector result" aria-label="Transaction status" aria-live="polite">
      <ResultTitle title={title} value={hash} headHeight={headHeight} pill="Included" tone="now" />
      <div className="result-section">
        <div className="around">
          <h3>
            <Icon name="layers" />
            Inclusion
          </h3>
          {matches ? <Link onClick={() => choose(block)}>Block {height}</Link> : <ExplorerLink kind="block" value={blockHash}>Block {height}</ExplorerLink>}
        </div>
        <Facts
          pairs={[
            ["Depth", depth],
            ["Position in block", matches ? position + 1 + " of " + block.txHashes.length : position + 1],
          ]}
        />
      </div>
      {!tx && (
        <p className="note">
          {block
            ? matches
              ? "The transaction body is unavailable."
              : "The inclusion block does not match this transaction."
            : typeof lookup === "string"
              ? lookup
              : "Reading transaction details…"}
        </p>
      )}
      {(tx || delayed) && (
        <div className="result-section">
          <div className="around">
            <h3>
              <Icon name={payment ? "out" : "shield"} />
              {payment ? "Payment" : "Details"}
            </h3>
            {waiting && <Countdown at={delayed.releaseAt} now={navigation.now} />}
            {payment && <span className={"pill " + (waiting ? "wait" : dropped ? "bad" : "now")}>{payment}</span>}
          </div>
          <Facts pairs={paymentRows} />
        </div>
      )}
      <details className="result-section">
        <summary>
          Transaction details
          <Icon name="down" />
        </summary>
        <Facts pairs={details} />
      </details>
    </section>
  );
}

function ResultTitle({
  title,
  value,
  account,
  headHeight,
  pill,
  tone,
}: {
  title: string;
  value: string;
  account?: boolean;
  headHeight: number;
  pill?: string;
  tone: string;
}) {
  return (
    <>
      <div className="block-title">
        <h3>{title}</h3>
        {pill && <span className={"pill " + tone}>{pill}</span>}
        <span className="spacer" />
        <span className="as-of">At block <BlockLink height={headHeight} /></span>
      </div>
      <div className="result-id">
        <CopyFull explore={account ? "account" : "tx"} what={account ? "account address" : "transaction hash"} value={value} />
      </div>
    </>
  );
}

function Link({ children, onClick }: { children: ReactNode; onClick: () => void }) {
  return (
    <button className="jump" onClick={onClick}>
      {children}
      <Icon name="right" size={14} />
    </button>
  );
}

function AccountLink({ address, labelOf, showAccount }: Navigation & { address: string }) {
  return <Link onClick={() => showAccount({ address, index: undefined })}>{labelOf(address)}</Link>;
}

function dateTime(seconds: number) {
  const date = new Date(seconds * 1000);
  if (Number.isNaN(date.getTime())) return utcTime(seconds);
  const day = date.toLocaleDateString("en-GB", { timeZone: "UTC", day: "numeric", month: "short" });
  return day + " · " + utcTime(seconds);
}
