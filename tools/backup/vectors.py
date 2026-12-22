#!/usr/bin/env python3
"""Writes vectors/cipher/chacha20-poly1305.txt with OpenSSL's ChaCha20-Poly1305, by way of the Python package `cryptography`.

    tools/backup/vectors.py > vectors/cipher/chacha20-poly1305.txt

A line has key, nonce, what stands beside the text, the text, and the encrypted text with its tag, in hexadecimal, and - for nothing. The first one is RFC 8439's, section 2.8.2, whose result stands here as the RFC
has it. The lengths of the others go over each end of a block, of the eight blocks that crates/cipher makes at once, and of 16 bytes.
"""

import random

from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305

RFC = (
    bytes(range(0x80, 0xA0)),
    bytes.fromhex("070000004041424344454647"),
    bytes.fromhex("50515253c0c1c2c3c4c5c6c7"),
    b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.",
)
SEALED = bytes.fromhex(
    "d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d63dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b3692ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc3ff4def08e4b7a9de576d26586cec64b6116"
    "1ae10b594f09e26a7e902ecbd0600691"
)


def main():
    assert ChaCha20Poly1305(RFC[0]).encrypt(RFC[1], RFC[3], RFC[2]) == SEALED
    chance = random.Random(8439)
    cases = [RFC]
    lengths = [*range(0, 34), 47, 48, 49, 63, 64, 65, 127, 128, 129, 255, 256, 257, 447, 448, 449, 511, 512, 513, 575, 576, 577, 1023, 1024, 1025, 1100, 4099]
    for length in lengths:
        cases.append((chance.randbytes(32), chance.randbytes(12), chance.randbytes(chance.choice([0, 1, 12, 15, 16, 17, 40])), chance.randbytes(length)))
    # Words that are as large as they can be make the longest carries.
    for byte in (0x00, 0xFF):
        for length in (16, 64, 640):
            cases.append((bytes([byte]) * 32, bytes([byte]) * 12, bytes([byte]) * 16, bytes([byte]) * length))
    for key, nonce, beside, text in cases:
        print(*(part.hex() or "-" for part in (key, nonce, beside, text, ChaCha20Poly1305(key).encrypt(nonce, text, beside or None))))


main()
