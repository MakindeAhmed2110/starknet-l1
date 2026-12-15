// The signer derives funded accounts by position in this list. Never sort or
// discard unknown IDs since either would change the derivation indices.
const names = [undefined, "SLH-DSA-SHA2-128s", "SLH-BLAKE2s-128s", "SLH-BLAKE2s-128f", "SLH-DSA-SHA2-128f"];

export function networkSchemes(ids) {
  if (!Array.isArray(ids) || ids.length === 0 || ids.length >= names.length) return undefined;
  const schemes = [];
  let previous = 0;
  for (const id of ids) {
    if (!Number.isInteger(id) || id <= previous || id >= names.length) return undefined;
    schemes.push(names[id]);
    previous = id;
  }
  return schemes;
}
