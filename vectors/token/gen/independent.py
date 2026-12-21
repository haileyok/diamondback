#!/usr/bin/env python3
"""Tokens made and checked by PyJWT, over Python's hmac and OpenSSL. It shares no code with the reference or with us.

    independent.py make > ../independent.txt    hs KEY HEADER CLAIMS TOKEN | service DID_KEY HEADER CLAIMS TOKEN, all in hex
    independent.py agree < ../reference.txt     whether PyJWT finds the same signatures good and bad as the reference did
    independent.py check < what we signed       fails on any token that PyJWT refuses or reads otherwise

Made with PyJWT 2.10.1 and cryptography 46.0.5. OpenSSL's nonces are random, so `make` gives other tokens each time, and half of
their signatures have a high s.
"""

import hashlib
import json
import sys

import jwt
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

SYMBOLS = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
CURVES = {"ES256K": (ec.SECP256K1(), b"\xe7\x01"), "ES256": (ec.SECP256R1(), b"\x80\x24")}


def some(name):
    return hashlib.sha256(f"diamondback independent {name}".encode()).digest()


def did_key(key, alg):
    number = int.from_bytes(CURVES[alg][1] + key.public_bytes(Encoding.X962, PublicFormat.CompressedPoint))
    text = ""
    while number:
        number, digit = divmod(number, 58)
        text = SYMBOLS[digit] + text
    return "did:key:z" + text


def key_of(text):
    number = 0
    for symbol in text.removeprefix("did:key:z"):
        number = number * 58 + SYMBOLS.index(symbol)
    whole = number.to_bytes(35)
    for alg, (curve, prefix) in CURVES.items():
        if whole[:2] == prefix:
            return alg, ec.EllipticCurvePublicKey.from_encoded_point(curve, whole[2:])
    raise ValueError(text)


def claims_of(i):
    claims = {"iss": f"did:plc:{some(i).hex()[:24]}", "aud": "did:web:api.bsky.app#bsky_appview", "exp": 1797615505 + i}
    if i % 2:
        claims["lxm"] = "com.atproto.repo.uploadBlob"
    if i % 3 == 0:
        claims |= {"nonce": None, "text": "é🦋\n\"\\/", "nested": {"a": [1, -2, 1.5, True, None, []]}}
    return claims


def make():
    print("# Made by gen/independent.py, whose head says what the fields are")

    def say(kind, key, headers, claims, token):
        parts = [jwt.utils.base64url_decode(part) for part in token.split(".")[:2]]
        assert json.loads(parts[1]) == claims
        print(kind, key.hex(), parts[0].hex(), parts[1].hex(), token.encode().hex())

    for i in range(100):
        key = (some(f"key {i}") * 4)[: 1 + i]
        claims = {"scope": "com.atproto.access", "sub": claims_of(i)["iss"], **claims_of(i)}
        headers = {"typ": "at+jwt"} if i % 2 else {"kid": "one"}
        say("hs", key, headers, claims, jwt.encode(claims, key, "HS256", headers))
    for i in range(200):
        alg = ["ES256K", "ES256"][i % 2]
        key = ec.derive_private_key(int.from_bytes(some(f"secret {i}")), CURVES[alg][0])
        claims = claims_of(i // 2)
        say("service", did_key(key.public_key(), alg).encode(), None, claims, jwt.encode(claims, key, alg))


def read(kind, key, token):
    """The header and the claims' bytes, or None if the signature isn't good."""
    alg, key = ("HS256", key) if kind.endswith("hs") else key_of(key.decode())
    try:
        whole = jwt.PyJWS().decode_complete(token.decode(), key, [alg])
    except (jwt.InvalidTokenError, UnicodeDecodeError):
        return None
    return whole["header"], whole["payload"]


def fields(line):
    first, *rest = line.split()
    return first, [bytes.fromhex(field) if field != "-" else b"" for field in rest]


def agree():
    counts = {"good": 0, "bad": 0}
    for line in sys.stdin:
        if not line.startswith("verify-"):
            continue
        kind, key, token, verdict, why, header, claims, label = line.split()
        # Three things are left out, as PyJWT has other rules for them: `b64` (RFC 7797), headers that aren't UTF-8, and signatures in DER.
        header = bytes.fromhex(header.strip("-")).decode() or "{}"
        if json.loads(header).get("b64") is False or "\ufffd" in header or label.endswith("_in_DER"):
            continue
        found = read(kind, bytes.fromhex(key), bytes.fromhex(token) if token != "-" else b"")
        if verdict == "ok" and why == "-":
            expected = "good"
        elif verdict in ("ERR_JWS_SIGNATURE_VERIFICATION_FAILED", "BadJwtSignature"):
            expected = "bad"
        else:
            continue
        if (found is not None) != (expected == "good"):
            sys.exit(f"PyJWT: {found} for {line}")
        counts[expected] += 1
    print("PyJWT agrees with the reference:", counts)


def check():
    counts = {}
    for line in sys.stdin:
        kind, (key, token, header, claims) = fields(line)
        found = read(kind, key, token)
        if found is None or found[0] != json.loads(header) or json.loads(found[1]) != json.loads(claims):
            sys.exit(f"PyJWT: {found} for {line}")
        counts[kind] = counts.get(kind, 0) + 1
    print("PyJWT reads what we signed:", counts)


{"make": make, "agree": agree, "check": check}[sys.argv[1]]()
