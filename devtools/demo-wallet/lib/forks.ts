import type { ForkBlock } from "./nodeApi";

/** One path per end block, newest first. Only a parent hash can establish a shared block. */
export function forkPaths(blocks: ForkBlock[], current: ForkBlock[]): ForkBlock[][] {
  const paths: ForkBlock[][] = [];
  const oldest = current[0];
  const side = new Map(blocks.map(block => [block.hash, block]));
  const byHash = new Map([...current, ...blocks].map(block => [block.hash, block]));
  // Check all links before walking any path. Heights must strictly decrease, even
  // at the window boundary where a missing parent is allowed.
  if (byHash.size !== current.length + blocks.length) throw new Error("Duplicate block.");
  for (const block of blocks) {
    const parent = byHash.get(block.parentHash);
    if (!oldest || block.height === 0 || block.height < oldest.height ||
        (parent ? parent.height !== block.height - 1 : block.height !== oldest.height)) {
      throw new Error("Inconsistent fork data.");
    }
  }
  const parents = new Set(blocks.map(block => block.parentHash));
  for (const block of blocks) {
    if (parents.has(block.hash)) continue;
    const path = [block];
    let parent = side.get(block.parentHash);
    while (parent) {
      path.push(parent);
      parent = side.get(parent.parentHash);
    }
    paths.push(path);
  }
  return paths.sort((a, b) => b[0]!.height - a[0]!.height || a[0]!.hash.localeCompare(b[0]!.hash));
}
