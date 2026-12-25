"use client";

import { useEffect, useRef, useState } from "react";

import { shortAddress } from "@/lib/recipient";

import { ExplorerLink, type Reference } from "./ExplorerLink";

/** How long the copy button shows its check after a copy, in milliseconds. */
const COPIED_MS = 1_400;

/** A button that copies `value`, labelled "Copy `what`", showing a check for a moment after. */
function CopyButton({ value, what, size = 14 }: { value: string; what: string; size?: number }) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  return (
    <button
      type="button"
      className={copied ? "copy copied" : "copy"}
      aria-label={copied ? "Copied" : `Copy ${what}`}
      title={copied ? "Copied" : `Copy ${what}`}
      onClick={() => {
        // No Clipboard API outside a secure context, such as a page on plain HTTP: nothing to do.
        if (navigator.clipboard === undefined) return;
        navigator.clipboard
          .writeText(value)
          .then(() => {
            setCopied(true);
            clearTimeout(timer.current);
            timer.current = setTimeout(() => setCopied(false), COPIED_MS);
          })
          .catch(() => setCopied(false));
      }}
    >
      {copied ? <CheckIcon size={size} /> : <CopyIcon size={size} />}
    </button>
  );
}

interface CopyProps {
  value: string;
  what: string;
  explore?: Reference;
}

function Identifier({ value, explore, short, label }: CopyProps & { short?: boolean; label?: string }) {
  const text = label ?? (short ? shortAddress(value) : value);
  return explore ? (
    <ExplorerLink className="mono" kind={explore} value={value}>{text}</ExplorerLink>
  ) : (
    <span className="mono" title={short ? value : undefined}>{text}</span>
  );
}

/** `value` shortened (0x0243…e541) in a chip, with its copy button. `plain` drops the chip's box. */
export function CopyChip({ plain = false, ...props }: CopyProps & { plain?: boolean; label?: string }) {
  return (
    <span className={plain ? "chip plain" : "chip"}>
      <Identifier {...props} short />
      <CopyButton value={props.value} what={props.what} size={plain ? 13 : 14} />
    </span>
  );
}

/** `value` whole, wrapped, with its copy button at its end. */
export function CopyFull(props: CopyProps) {
  return (
    <span className="copy-full">
      <Identifier {...props} />
      <CopyButton value={props.value} what={props.what} />
    </span>
  );
}

function CopyIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="9" y="9" width="12" height="12" rx="2" />
      <path d="M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1" />
    </svg>
  );
}

function CheckIcon({ size }: { size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M20 6 9 17l-5-5" />
    </svg>
  );
}
