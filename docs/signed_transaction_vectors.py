#!/usr/bin/env python3
"""Writes `docs/signed_transaction_vectors.json`: signed transactions as a node takes them, the
bytes `spq_submitTransaction` is given.

A second implementation of a signed transaction, apart from `starknet-pq-ledger-core`: the body and
the transaction's hash come from `transaction_vectors.py`, beside this file, and the keys and
signatures from the `openssl` command (3.5 or later, which has SLH-DSA).
`starknet-pq-ledger-core`'s tests read the file and hold the crate to it
(`crates/starknet-pq-ledger-core/src/transaction_test.rs`).

Every key is of an SLH-DSA-SHA2 scheme, the two `openssl` has. SLH-BLAKE2s is this repository's
own, so nothing apart from it signs with it; an SLH-BLAKE2s authorization is framed the same
way, under its own scheme tag.

Usage: python3 docs/signed_transaction_vectors.py > docs/signed_transaction_vectors.json
"""

import json
import pathlib
import subprocess
import tempfile

from transaction_vectors import (
    BODIES,
    DAY,
    HOUR,
    SCHEME_TAGS,
    body,
    change_policy,
    encode_body,
    ledger_hash,
    list_of,
    policy,
    to_hex,
    transfer,
    triplet,
    tx_hash,
    uint,
)

ADDRESS_TAG = "SNPQ/ADDRESS/v0"
TX_AUTHORIZATION_CONTEXT = b"SNPQ/TX-AUTHORIZATION/v0"
OPENSSL_NAMES = {
    "slh_dsa_sha2_128s": "SLH-DSA-SHA2-128s",
    "slh_dsa_sha2_128f": "SLH-DSA-SHA2-128f",
}
SIGNATURE_BYTES = {"slh_dsa_sha2_128s": 7856, "slh_dsa_sha2_128f": 17088}
PUBLIC_KEY_BYTES = 32
# Most entries in the sender's list of signatures, and in the guardian's.
MAX_SENDER_SIGNATURES = 12
MAX_GUARDIAN_SIGNATURES = 6


def openssl(*arguments):
    """What the command writes to its output. Its errors go to this script's own."""
    return subprocess.run(["openssl", *arguments], check=True, stdout=subprocess.PIPE).stdout


class Signer:
    """A key of `scheme` made from `seed`: 48 bytes, SLH-DSA's `SK.seed || SK.prf || PK.seed`
    (FIPS 205, Algorithm 18)."""

    def __init__(self, scheme, seed, directory):
        self.scheme = scheme
        self.seed = seed
        self.key_file = str(pathlib.Path(directory) / f"{seed.hex()[:8]}-{scheme}.pem")
        openssl(
            "genpkey",
            "-algorithm",
            OPENSSL_NAMES[scheme],
            "-pkeyopt",
            f"hexseed:{seed.hex()}",
            "-out",
            self.key_file,
        )
        # The key ends its SubjectPublicKeyInfo: `PK.seed || PK.root`.
        public_key_info = openssl("pkey", "-in", self.key_file, "-pubout", "-outform", "DER")
        self.public_key = public_key_info[-PUBLIC_KEY_BYTES:]
        assert self.public_key[:16] == seed[32:], "a public key starts with PK.seed"
        self.directory = directory

    def encoded_key(self):
        """A public key on the wire: its scheme's tag, then its bytes."""
        return uint(SCHEME_TAGS[self.scheme], 1) + self.public_key

    def address(self):
        return ledger_hash(ADDRESS_TAG, self.encoded_key())

    def authorization(self, hash_to_sign):
        """An authorization: the key as on the wire, then its signature of the transaction's
        hash. The signature is the deterministic one of FIPS 205 (Algorithm 22 with `opt_rand`
        set to `PK.seed`), under the context string of a transaction's authorization."""
        message_file = pathlib.Path(self.directory) / "message"
        message_file.write_bytes(hash_to_sign)
        signature = openssl(
            "pkeyutl",
            "-sign",
            "-rawin",
            "-inkey",
            self.key_file,
            "-in",
            str(message_file),
            "-pkeyopt",
            f"hexcontext-string:{TX_AUTHORIZATION_CONTEXT.hex()}",
            "-pkeyopt",
            "deterministic:1",
        )
        assert len(signature) == SIGNATURE_BYTES[self.scheme], len(signature)
        return self.encoded_key() + signature

    def fields(self):
        return {
            "scheme": self.scheme,
            "seed": to_hex(self.seed),
            "public_key": to_hex(self.public_key),
            "address": to_hex(self.address()),
        }


def in_list_order(signers):
    """A list of signatures is in the order of its keys as encoded, and names no key twice."""
    return sorted(signers, key=Signer.encoded_key)


def encode_transaction(network, fields, sender_signers, guardian_signers):
    """A signed transaction: the body, then the sender's list of authorizations and the
    guardian's, each after its count in one byte. Every authorization signs the transaction's
    hash, which is of the network's ID, then the body."""
    encoding = encode_body(fields)
    hash_to_sign = tx_hash(network, encoding)
    assert len(sender_signers) <= MAX_SENDER_SIGNATURES
    assert len(guardian_signers) <= MAX_GUARDIAN_SIGNATURES
    for signers in (sender_signers, guardian_signers):
        assert signers == in_list_order(signers)
        encoding += list_of([signer.authorization(hash_to_sign) for signer in signers])
    return hash_to_sign, encoding


def signed_transactions(directory):
    """(name, the network's ID, the body, the sender's signers, the guardian's signers)."""

    def signer(scheme, byte):
        return Signer(scheme, bytes([byte]) * 48, directory)

    owner = signer("slh_dsa_sha2_128s", 0x11)
    second_owner = signer("slh_dsa_sha2_128s", 0x12)
    fast_owner = signer("slh_dsa_sha2_128f", 0x13)
    guardian_key = signer("slh_dsa_sha2_128s", 0x21)
    watcher = signer("slh_dsa_sha2_128f", 0x31)
    sender = to_hex(owner.address())
    one_transfer = BODIES["one_transfer"][1]["action"]

    def key_slot(key):
        return {"scheme": key.scheme, "public_key": to_hex(key.public_key)}

    recovered_policy = policy(
        keys=[[key_slot(second_owner)]],
        change_policy_triplets=[triplet(False, 1, 0), triplet(True, 0, DAY)],
        guardian=to_hex(guardian_key.address()),
    )
    return [
        # What an account that has never changed its policy sends: its address is its key's.
        ("transfer_signed_by_its_sender", "1", body(one_transfer, sender=sender), [owner], []),
        (
            "transfer_signed_by_three_owners_and_a_guardian",
            "1",
            body(transfer(1, one_transfer["transfer"]["transfers"]), sender=sender),
            in_list_order([owner, second_owner, fast_owner]),
            [guardian_key],
        ),
        # A recovery: a row that asks for the guardian and for no owner.
        (
            "policy_change_signed_by_the_guardian_alone",
            "1",
            body(change_policy(1, recovered_policy), sender=sender),
            [],
            [guardian_key],
        ),
        (
            "alert_signed_by_a_watcher_on_network_2",
            "2",
            body({"alert_seconds": 2 * HOUR}, sender=sender),
            [watcher],
            [],
        ),
    ]


def undecodable():
    """(name, the bytes, why they do not decode as a signed transaction). The signatures of
    these are zeros: decoding reads a signature's length and does not verify it."""
    transfer_body = encode_body(BODIES["one_transfer"][1])

    def entry(scheme, key_byte, num_signature_bytes=None):
        if num_signature_bytes is None:
            num_signature_bytes = SIGNATURE_BYTES[scheme]
        return (
            uint(SCHEME_TAGS[scheme], 1)
            + bytes([key_byte]) * PUBLIC_KEY_BYTES
            + bytes(num_signature_bytes)
        )

    small = "slh_dsa_sha2_128s"
    return [
        ("no_lists", transfer_body, "a body with neither list of signatures"),
        ("no_guardian_list", transfer_body + list_of([]), "the guardian's list is missing"),
        (
            "trailing_byte",
            transfer_body + list_of([]) + list_of([]) + b"\x00",
            "a byte follows the guardian's list",
        ),
        (
            "thirteen_sender_signatures",
            transfer_body + uint(MAX_SENDER_SIGNATURES + 1, 1),
            "the sender's list holds at most 12 signatures",
        ),
        (
            "seven_guardian_signatures",
            transfer_body + list_of([]) + uint(MAX_GUARDIAN_SIGNATURES + 1, 1),
            "the guardian's list holds at most 6 signatures",
        ),
        (
            "unknown_scheme_0",
            transfer_body + uint(1, 1) + uint(0, 1),
            "scheme tag 0 is no scheme",
        ),
        (
            "unknown_scheme_5",
            transfer_body + uint(1, 1) + uint(5, 1),
            "scheme tag 5 is no scheme",
        ),
        (
            "signature_cut_short",
            transfer_body
            + list_of([entry(small, 1, SIGNATURE_BYTES[small] - 1)])
            + list_of([]),
            "the signature ends a byte before its scheme's length, and the count of the "
            "guardian's list is read as its last byte",
        ),
        (
            "sender_keys_out_of_order",
            transfer_body + list_of([entry(small, 2), entry(small, 1)]) + list_of([]),
            "the keys of a list are in increasing order",
        ),
        (
            "guardian_key_twice",
            transfer_body + list_of([]) + list_of([entry(small, 1), entry(small, 1)]),
            "a list names a key once",
        ),
    ]


def main():
    with tempfile.TemporaryDirectory() as directory:
        vectors = []
        for name, network, fields, sender_signers, guardian_signers in signed_transactions(
            directory
        ):
            hash_to_sign, encoding = encode_transaction(
                network, fields, sender_signers, guardian_signers
            )
            vectors.append(
                {
                    "name": name,
                    "network": network,
                    "body": fields,
                    "tx_hash": to_hex(hash_to_sign),
                    "sender_signers": [signer.fields() for signer in sender_signers],
                    "guardian_signers": [signer.fields() for signer in guardian_signers],
                    "encoding": to_hex(encoding),
                }
            )
        document = {
            "source": "docs/signed_transaction_vectors.py, an implementation apart from "
            "starknet-pq-ledger-core, with the keys and deterministic signatures of FIPS 205 "
            "SLH-DSA, which any conforming signer reproduces byte for byte.",
            "vectors": vectors,
            "undecodable": [
                {"name": name, "encoding": to_hex(encoding), "why": why}
                for name, encoding, why in undecodable()
            ],
        }
    print(json.dumps(document, indent=2))


if __name__ == "__main__":
    main()
