"use client";

import { createContext, useContext, type ReactNode } from "react";

export type Reference = "account" | "tx" | "block";

/** Keep signing and editing sheets mounted in their original tab. */
export const InWalletSheet = createContext(false);

export function explorerTarget(fragment: string) {
  // A safe integer block height has at most 16 decimal digits.
  const match = /^#(account|tx|block)\/(0x[0-9a-f]{64}|\d{1,16})$/i.exec(fragment);
  if (!match) return;
  const value = match[2]!.toLowerCase();
  const kind = match[1]!.toLowerCase();
  if (value.startsWith("0x")) {
    if (kind === "account") return { kind: "Account", address: value, index: undefined } as const;
    if (kind === "tx") return { kind: "Transaction", hash: value } as const;
    return { kind: "Block", blockHash: value } as const;
  }
  if (kind === "block" && Number.isSafeInteger(Number(value))) {
    return { kind: "Block", height: Number(value) } as const;
  }
}

export function ExplorerLink({ kind, value, className = "", children }: {
  kind: Reference;
  value: string | number;
  className?: string;
  children: ReactNode;
}) {
  const separate = useContext(InWalletSheet);
  return (
    <a
      className={"explorer-link " + className}
      href={`#${kind}/${value}`}
      title={String(value)}
      onClick={(event) => {
        // Following the same fragment again does not fire hashchange.
        if (!separate && location.hash === event.currentTarget.hash && !event.ctrlKey && !event.metaKey) {
          globalThis.scrollTo?.({ top: 0 });
        }
      }}
      target={separate ? "_blank" : undefined}
      rel={separate ? "noopener" : undefined}
    >
      {children}
      {separate && <span className="visually-hidden"> (opens in a new tab)</span>}
    </a>
  );
}

export function BlockLink({ height, children }: { height: number; children?: ReactNode }) {
  return <ExplorerLink kind="block" value={height} className="num">{children ?? height.toLocaleString("en-US")}</ExplorerLink>;
}
