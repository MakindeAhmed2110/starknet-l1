/**
 * Waits until the chain's head is no longer `previousHash`, polling `readHead` every `pollMs`, and
 * fails once `timeoutMs` has passed: a wait on the chain always has a deadline. `sleep` and
 * `now` are the clock; tests pass their own.
 */
export async function waitForNewHead(
  readHead: () => Promise<{ hash: string }>,
  previousHash: string,
  timeoutMs: number,
  pollMs = 2_000,
  sleep: (ms: number) => Promise<void> = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now: () => number = () => Date.now(),
): Promise<void> {
  const deadline = now() + timeoutMs;
  for (;;) {
    const head = await readHead();
    if (head.hash !== previousHash) {
      return;
    }
    if (now() >= deadline) {
      throw new Error(`no new block within ${Math.round(timeoutMs / 1000)} s`);
    }
    await sleep(pollMs);
  }
}
