# Wallet key derivation

How a wallet turns a mnemonic into the signing keys of Starknet L1 accounts. A wallet that
follows it shows the same accounts as every other wallet given the same mnemonic.

This is a convention between wallets, not a rule of the network: a node sees public keys and
signatures, never how a key was made. It must not change once wallets ship with it, since a
change would leave their users' accounts out of reach. A later scheme for deriving keys takes
another root label and leaves this one as it is.

## The derivation

```text
S    = BIP-39 seed of (mnemonic, passphrase), 64 bytes
K    = key of the SLIP-0021 node m/"Starknet L1 account"/<scheme name>/u32be(i) of S
seed = HMAC-SHA512(key = K, message = "<scheme name> keygen")[0..48]
     = SK.seed || SK.prf || PK.seed
```

The inputs are a mnemonic, an optional passphrase, a signature scheme and an account index
`i`. Step by step, with every byte string spelled out:

1. **The BIP-39 seed.** `S = PBKDF2-HMAC-SHA512(password = mnemonic, salt = "mnemonic" ||
   passphrase, 2048 iterations, 64 bytes)`, both strings in UTF-8 NFKD, as
   [BIP-39](https://github.com/bitcoin/bips/blob/master/bip-0039.mediawiki) defines it. With no
   passphrase the salt is `"mnemonic"`. `S` is exactly 64 bytes: a seed of another length is an
   error, not another wallet.
2. **The account's node.** Under
   [SLIP-0021](https://github.com/satoshilabs/slips/blob/master/slip-0021.md), the master node
   is `HMAC-SHA512(key = "Symmetric key seed", message = S)`, the child of a node at a label is
   `HMAC-SHA512(key = node[0..32], message = 0x00 || label)`, and the key of a node is
   `node[32..64]`. `K` is the key of the node reached from the master node by three labels, in
   this order:
   - `"Starknet L1 account"`, 19 bytes of ASCII;
   - the scheme's name, in ASCII, from the table below;
   - the account index as 4 bytes, big-endian.
3. **The keygen seed.** `HMAC-SHA512(key = K, message = <scheme name> || " keygen")`, where
   `" keygen"` is 7 bytes of ASCII that begin with a space. Its first 48 bytes are the seed.
4. **The key pair.** The seed is `SK.seed || SK.prf || PK.seed`, 16 bytes each, the three inputs
   of FIPS 205's `slh_keygen_internal` (Algorithm 18) at the scheme's parameters. The public key
   is `PK.seed || PK.root`, 32 bytes.

### Scheme names

The name is the one `SignatureScheme::name()` returns in `crates/ledger_core`. It is
case-sensitive and has no terminator.

| Tag on the wire | Name in the derivation |
|---|---|
| 1 | `SLH-DSA-SHA2-128s` |
| 2 | `SLH-BLAKE2s-128s` |
| 3 | `SLH-BLAKE2s-128f` |
| 4 | `SLH-DSA-SHA2-128f` |

### Account index

An index is from 0 to 2^31 - 1, inclusive. A larger one is refused. A wallet's first account
under a scheme is index 0, and it counts up from there.

## What follows from it

- **Each scheme has its own keys.** The scheme's name is in the path and in the keygen message,
  so no secret is ever used under two hash functions or two parameter sets, and the same index
  under two schemes gives two unrelated keys.
- **No network is in the path.** One mnemonic gives the same keys, and so the same addresses, on
  every Starknet L1 network. The derivation does nothing against a transaction signed for one
  network being valid on another: that depends on what the transaction's hash commits to.
- **The index label is 4 bytes, not text.** SLIP-0021 suggests writing an integer label in
  decimal ASCII. This convention writes it as 4 big-endian bytes, so index 1 is the label
  `0x00000001`, not `"1"`.

## What it leaves open

- **Addresses.** The address of the account a key controls is the ledger's to define: under the
  default account definition it is the hash of the public key with its scheme
  (`PublicKey::address` in `crates/ledger_core`). The test vectors carry the address the ledger
  gives today, and change with it.
- **Other keys of an account.** An account's config can name several keys and a guardian. Which
  index a wallet uses for them is not set here.
- **Finding accounts.** How many unused indices a wallet scans past when it restores a mnemonic
  is not set here.

## Test vectors

[`wallet_key_derivation_vectors.json`](wallet_key_derivation_vectors.json) has sixteen accounts:
for each of the four schemes, index 0, index 1, index 0 under the passphrase `TREZOR`, and the
largest index, all for the BIP-39 test mnemonic `abandon` eleven times then `about`. Each entry
gives every step, so an implementation that differs can see where:

| Field | What |
|---|---|
| `mnemonic`, `passphrase` | The inputs of step 1. An empty passphrase is no passphrase. |
| `bip39_seed` | `S`. |
| `scheme`, `account_index` | The scheme's name and the index `i`. |
| `slip21_key` | `K`. |
| `keygen_seed` | The 48-byte seed of step 3. |
| `public_key` | `PK.seed || PK.root`. |
| `address` | The address the ledger gives that key under the default account definition. |

Byte strings are `0x` and lowercase hex. The mnemonic is public: never fund these accounts on a
network whose tokens have value.

The reference implementation is `devtools/demo-wallet/signer/src/mnemonic_account.rs`, on the
ledger's own key generation. It starts from `bip39_seed`, and its tests hold every later field
of every vector to what it gives, so CI fails if the ledger and the vectors part. They hold
`bip39_seed` itself to two pinned seeds: the one under `TREZOR` is among BIP-39's own test
vectors, and the one under no passphrase was computed apart from this repository. Its SLIP-0021
is checked against that standard's own example. Beyond that:

- `bip39_seed`, `slip21_key` and `keygen_seed` were also computed with Python's `hashlib` and
  `hmac`.
- The six public keys of the two 128s schemes at index 0, at index 1 and under the passphrase
  are those that [Krusty KMS](https://github.com/starknet-innovation/krusty-kms), which
  implements this derivation and those schemes on its own, pins for the same inputs. The keys
  of the two 128f schemes, and those at the largest index, have no such second source.
