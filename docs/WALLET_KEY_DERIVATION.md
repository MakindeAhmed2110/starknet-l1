# Wallet key derivation

How a wallet turns a mnemonic into the signing keys of Starknet L1 accounts. A wallet that
follows it shows the same accounts as every other wallet given the same mnemonic.

This is a convention between wallets, not a rule of the network: a node sees public keys and
signatures, never how a key was made. It must not change once wallets ship with it, since a
change would leave their users' accounts out of reach. A later scheme for deriving keys takes
another label prefix and leaves this one as it is.

## The derivation

```text
S    = BIP-39 seed of (mnemonic, passphrase), 64 bytes
K    = key of the SLIP-0021 node m/<label> of S
       label = "Starknet L1 account:" || <scheme name> || ":" || decimal(i)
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
   `node[32..64]`. `K` is the key of the child of the master node at one label, which is these
   bytes in this order, with nothing between them or after them:
   - `"Starknet L1 account:"`, 20 bytes of ASCII that end with a colon;
   - the scheme's name, in ASCII, from the table below;
   - `":"`, one byte;
   - the account index in decimal ASCII: the digits `0` to `9`, most significant first, with
     no leading zero, no sign and no separator. Index 0 is `"0"`, one byte, and the largest
     index is `"2147483647"`, ten bytes.

   So the label of index 1 under `SLH-DSA-SHA2-128s` is the 39 bytes of ASCII
   `Starknet L1 account:SLH-DSA-SHA2-128s:1`.

   The `0x00` before the label is SLIP-0021's and is not part of the label. An interface that
   asks for the label with that byte in front takes `0x00 || label`, and one that puts it there
   itself takes the label.
3. **The keygen seed.** `HMAC-SHA512(key = K, message = <scheme name> || " keygen")`, where
   `" keygen"` is 7 bytes of ASCII that begin with a space. Its first 48 bytes are the seed.
4. **The key pair.** The seed is `SK.seed || SK.prf || PK.seed`, 16 bytes each, the three inputs
   of FIPS 205's `slh_keygen_internal` (Algorithm 18) at the scheme's parameters. The public key
   is `PK.seed || PK.root`, 32 bytes.

### Scheme names

The name is the one `SignatureScheme::name()` returns in `crates/starknet-pq-ledger-core`. It is
case-sensitive and has no terminator. No name holds a colon, and none may: the colon after
the name is what ends it in the label. None holds a slash either.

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

- **The path is one label.** The account's node is a child of the master node, so a signer
  that gives an application the key of such a child and nothing else of the tree can follow
  the convention. A hardware wallet's operating system may work that way: it never shows an
  application the seed or the half of a node that children are derived from, and it can hold an
  application to the labels that begin with `"Starknet L1 account:"`.
- **A label reads one way.** The prefix is fixed, the scheme's name holds no colon, and an
  index has one way to be written, so two different pairs of scheme and index never give one
  label. A label with a leading zero in its index, such as one that ends with `:01`, is no
  account's.
- **The separator is not a slash.** SLIP-0021 writes a path with a slash between its labels,
  so a label with slashes in it would read as a path of three labels, which gives other keys
  and no error. No label holds a slash: its three parts are joined by colons, and it is one
  label.
- **Each scheme has its own keys.** The scheme's name is in the label and in the keygen message,
  so no secret is ever used under two hash functions or two parameter sets, and the same index
  under two schemes gives two unrelated keys.
- **No network is in the label.** One mnemonic gives the same keys, and so the same addresses, on
  every Starknet L1 network. The derivation does nothing against a transaction signed for one
  network being valid on another: that depends on what the transaction's hash commits to.
- **A label is text.** The index is in decimal ASCII, as SLIP-0021 suggests for an integer in
  a label, so every byte of a label is printable ASCII and none is zero. A signer that takes
  the label as a string, or that a zero byte would end, reads it whole.

## What it leaves open

- **Addresses.** The address of the account a key controls is the ledger's to define: under the
  default account definition it is the hash of the public key with its scheme
  (`PublicKey::address` in `crates/starknet-pq-ledger-core`). The test vectors carry the address the ledger
  gives today, and change with it.
- **Other keys of an account.** An account's policy can name several keys and a guardian. Which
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
| `slip21_label` | The label of step 2, without SLIP-0021's `0x00`. |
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

- `bip39_seed`, `slip21_label`, `slip21_key`, `keygen_seed` and, from each public key, `address`
  were also computed with Python's `hashlib` and `hmac`.
- The eight public keys of the two SHA-2 schemes are those OpenSSL 4.1.1 generates from the
  same keygen seeds. The eight of the two BLAKE2s schemes have no such second source: they come
  from the ledger's key generation alone.
