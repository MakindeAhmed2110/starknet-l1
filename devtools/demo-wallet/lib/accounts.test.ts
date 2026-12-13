import { describe, expect, it } from "vitest";

import {
  type OwnAccount,
  UNREPORTED_TRANSFER_DELAYS,
  fundedKeyRef,
  keyName,
  mergeOwnAccounts,
  nextOwnLabel,
  randomSeedHex,
  movedWatched,
  staleAddresses,
  staleWatched,
  withWatched,
} from "./accounts";

describe("randomSeedHex", () => {
  it("writes the generator's bytes as 0x hex of the asked length", () => {
    const counting = (bytes: Uint8Array) => bytes.map((_, index) => index * 17);
    expect(randomSeedHex(4, counting)).toBe("0x00112233");
    expect(randomSeedHex(48)).toMatch(/^0x[0-9a-f]{96}$/);
  });

  it("draws different seeds each time", () => {
    expect(randomSeedHex(48)).not.toBe(randomSeedHex(48));
  });
});

describe("nextOwnLabel", () => {
  const account = (label: string): OwnAccount => ({ label, scheme: "SLH-DSA-SHA2-128s", seed: "0x00", address: "0x00", createdAt: 0 });

  it("numbers accounts from 1 and skips labels in use", () => {
    expect(nextOwnLabel([])).toBe("My account 1");
    expect(nextOwnLabel([account("My account 1")])).toBe("My account 2");
    expect(nextOwnLabel([account("My account 2")])).toBe("My account 3");
  });
});

describe("fundedKeyRef", () => {
  const standard = { minSecs: 180, maxSecs: 172_800 };

  it("needs the block interval only for an account whose delay depends on it", () => {
    expect(fundedKeyRef(1, "SLH-BLAKE2s-128s", 510, undefined, standard)).toEqual({
      kind: "funded",
      network: 1,
      scheme: "SLH-BLAKE2s-128s",
      index: 510,
      blockIntervalSecs: 0,
      minTransferDelaySecs: 180,
      maxTransferDelaySecs: 172_800,
    });
    expect(fundedKeyRef(1, "SLH-BLAKE2s-128s", 509, undefined, standard)).toMatchObject({ blockIntervalSecs: 0 });
    expect(() => fundedKeyRef(1, "SLH-BLAKE2s-128s", 511, undefined, standard)).toThrow(
      "the node reports no block interval, which account 511's setup delay depends on",
    );
    expect(fundedKeyRef(1, "SLH-BLAKE2s-128s", 511, 60, standard)).toMatchObject({ blockIntervalSecs: 60 });
  });

  it("takes the delays of a devnet built before its node reported them from a node that reports none", () => {
    expect(UNREPORTED_TRANSFER_DELAYS).toEqual({ minSecs: 2, maxSecs: 604_800 });
    expect(fundedKeyRef(1, "SLH-BLAKE2s-128s", 509, 60, undefined)).toMatchObject({
      minTransferDelaySecs: 2,
      maxTransferDelaySecs: 604_800,
    });
    expect(fundedKeyRef(1, "SLH-BLAKE2s-128s", 509, 60, standard)).toMatchObject({
      minTransferDelaySecs: 180,
      maxTransferDelaySecs: 172_800,
    });
  });
});

describe("keyName", () => {
  it("names funded and seed keys apart", () => {
    const standard = { minSecs: 180, maxSecs: 172_800 };
    expect(keyName(fundedKeyRef(1, "SLH-BLAKE2s-128s", 511, 60, standard))).toBe(
      "funded/1/SLH-BLAKE2s-128s/60/180/172800/511",
    );
    // The interval and the delays are part of the name: account 511 has another address at
    // another interval, and account 509 under other delays.
    expect(keyName(fundedKeyRef(1, "SLH-BLAKE2s-128s", 511, 10, standard))).toBe(
      "funded/1/SLH-BLAKE2s-128s/10/180/172800/511",
    );
    expect(keyName(fundedKeyRef(1, "SLH-BLAKE2s-128s", 509, 60, { minSecs: 2, maxSecs: 172_800 }))).toBe(
      "funded/1/SLH-BLAKE2s-128s/60/2/172800/509",
    );
    expect(keyName({ kind: "seed", scheme: "SLH-DSA-SHA2-128s", seed: "0xab" })).toBe("seed/SLH-DSA-SHA2-128s/0xab");
  });
});

describe("mergeOwnAccounts", () => {
  const account = (address: string, createdAt: number): OwnAccount => ({
    label: `My account ${createdAt}`,
    scheme: "SLH-BLAKE2s-128s",
    seed: `0x${address.slice(2).repeat(48).slice(0, 96)}`,
    address,
    createdAt,
  });

  it("keeps an account another tab made after this one loaded", () => {
    const first = account("0x01", 1);
    const madeInOtherTab = account("0x02", 2);
    const madeHere = account("0x03", 3);
    expect(mergeOwnAccounts([first, madeInOtherTab], [first, madeHere])).toEqual([first, madeInOtherTab, madeHere]);
  });

  it("gives the same list whichever side holds what, so two tabs agree", () => {
    const first = account("0x01", 5);
    const second = account("0x02", 5);
    expect(mergeOwnAccounts([second], [first])).toEqual([first, second]);
    expect(mergeOwnAccounts([first], [second])).toEqual([first, second]);
    expect(mergeOwnAccounts([], [])).toEqual([]);
  });

  it("takes two entries of one seed as one account, at the address this tab holds", () => {
    // Stored under its key's own address by a wallet of the earlier transaction format; this tab
    // derived the address of its declaration.
    const stored = account("0x01", 1);
    const held = { ...stored, address: "0x0a" };
    const other = account("0x02", 2);
    expect(mergeOwnAccounts([stored, other], [held])).toEqual([held, other]);
    // The same seed under another scheme is another key, so another account.
    const otherScheme = { ...stored, scheme: "SLH-DSA-SHA2-128s", address: "0x0b" };
    expect(mergeOwnAccounts([stored], [otherScheme])).toEqual([stored, otherScheme]);
  });
});

describe("staleAddresses", () => {
  const account = (address: string, seed: string): OwnAccount => ({
    label: "My account 1",
    scheme: "SLH-BLAKE2s-128s",
    seed,
    address,
    createdAt: 1,
  });

  it("gives the derived address of each account stored under another one, and of no other", async () => {
    const derivedBySeed: Record<string, string> = { "0x0a": "0xa1", "0x0b": "0xb1", "0x0c": "0xc1" };
    const addressOf = async (own: OwnAccount) => derivedBySeed[own.seed] ?? "";
    const accounts = [account("0xa0", "0x0a"), account("0xb1", "0x0b"), account("0xc0", "0x0c")];
    expect(await staleAddresses(accounts, addressOf)).toEqual(
      new Map([
        ["0xa0", "0xa1"],
        ["0xc0", "0xc1"],
      ]),
    );
    expect(await staleAddresses([account("0xb1", "0x0b")], addressOf)).toEqual(new Map());
    expect(await staleAddresses([], addressOf)).toEqual(new Map());
  });

  it("fails when an address cannot be derived", async () => {
    const failing = async () => {
      throw new Error("the signer stopped");
    };
    await expect(staleAddresses([account("0xa0", "0x0a")], failing)).rejects.toThrow("the signer stopped");
  });
});

describe("staleWatched", () => {
  it("names the indexes whose address the derivation moved, once each, and leaves entries added by address", async () => {
    const now: Record<number, string> = { 504: "0x504new", 506: "0x506", 509: "0x509new" };
    const asked: number[] = [];
    const derived = await staleWatched(
      [
        { address: "0x504old", index: 504 },
        { address: "0x506", index: 506 },
        { address: "0x509old", index: 509 },
        { address: "0x509old", index: 509 },
        { address: "0xabc", index: undefined },
      ],
      async (index) => {
        asked.push(index);
        return now[index] ?? "";
      },
    );
    expect(derived).toEqual(
      new Map([
        [504, "0x504new"],
        [509, "0x509new"],
      ]),
    );
    // 509 twice is derived once; the entry added by address is not derived at all.
    expect(asked).toEqual([504, 506, 509]);
  });

  it("leaves an index whose derivation fails, and moves the others", async () => {
    const derived = await staleWatched(
      [
        { address: "0x511old", index: 511 },
        { address: "0x504old", index: 504 },
      ],
      async (index) => {
        if (index === 511) throw new Error("the node reports no block interval, which account 511's setup delay depends on");
        return "0x504new";
      },
    );
    expect(derived).toEqual(new Map([[504, "0x504new"]]));
  });
});

describe("movedWatched", () => {
  it("moves the entries added by index and keeps the others where they are", () => {
    expect(
      movedWatched(
        [
          { address: "0x504old", index: 504 },
          { address: "0xabc", index: undefined },
          { address: "0x506", index: 506 },
        ],
        new Map([[504, "0x504new"]]),
      ),
    ).toEqual([
      { address: "0x504new", index: 504 },
      { address: "0xabc", index: undefined },
      { address: "0x506", index: 506 },
    ]);
  });

  it("keeps the entry with the index where one moves onto an address watched by address", () => {
    // Watched by address first, then the index moves onto it: the index's entry stays, so it
    // keeps following its index.
    expect(
      movedWatched(
        [
          { address: "0x504new", index: undefined },
          { address: "0x504old", index: 504 },
        ],
        new Map([[504, "0x504new"]]),
      ),
    ).toEqual([{ address: "0x504new", index: 504 }]);
    // Two by address at one place keep the first.
    expect(
      movedWatched(
        [
          { address: "0xabc", index: undefined },
          { address: "0xabc", index: undefined },
        ],
        new Map(),
      ),
    ).toEqual([{ address: "0xabc", index: undefined }]);
  });
});

describe("withWatched", () => {
  type Watch = { address: string; index: number | undefined };
  const byAddress: Watch = { address: "0x504", index: undefined };
  const byIndex: Watch = { address: "0x504", index: 504 };

  it("adds an address not watched yet", () => {
    expect(withWatched([], byAddress)).toEqual([byAddress]);
    expect(withWatched<Watch>([{ address: "0xabc", index: undefined }], byIndex)).toEqual([
      { address: "0xabc", index: undefined },
      byIndex,
    ]);
  });

  it("keeps one entry per address, and gives an entry by address the index added for it", () => {
    // Address first, then its index: the entry takes the index and follows it from then on.
    expect(withWatched([byAddress], byIndex)).toEqual([byIndex]);
    // Index first, then the address: the index stays.
    expect(withWatched([byIndex], byAddress)).toEqual([byIndex]);
    // Another index for one address does not replace the one it carries. An add that changes
    // nothing gives back the same list.
    const indexed = [byIndex];
    expect(withWatched(indexed, { address: "0x504", index: 600 })).toBe(indexed);
    expect(withWatched(indexed, byAddress)).toBe(indexed);
    const addressed = [byAddress];
    expect(withWatched(addressed, byAddress)).toBe(addressed);
  });
});
