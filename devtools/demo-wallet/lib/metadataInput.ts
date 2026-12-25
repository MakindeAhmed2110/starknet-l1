/** A transaction's metadata as the Send form holds it. */

/** What a person typed as a transaction's metadata. */
export type MetadataInput =
  | { kind: "none" }
  | { kind: "metadata"; metadata: string }
  | { kind: "invalid"; reason: string };

/**
 * `text` as metadata: empty is none, `0x` and 64 hex digits are the 32 bytes, lowercased.
 * Anything else is refused, never padded or cut.
 */
export function parseMetadataInput(text: string): MetadataInput {
  const trimmed = text.trim();
  if (trimmed === "") {
    return { kind: "none" };
  }
  if (/^0x[0-9a-fA-F]{64}$/.test(trimmed)) {
    return { kind: "metadata", metadata: trimmed.toLowerCase() };
  }
  return { kind: "invalid", reason: "Metadata is 0x and 64 hex digits, or left empty for none." };
}
