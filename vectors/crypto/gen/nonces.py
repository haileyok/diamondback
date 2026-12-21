"""Makes ../nonces.txt: RFC 6979's first four candidates, by section 3.2 and Python's hmac, whatever a curve would make of them.

    python3 nonces.py > ../nonces.txt        secret digest candidate candidate candidate candidate

The digest is the one that `bits2octets` gives, so already modulo the order.
"""
import hashlib
import hmac


def candidates(secret, digest, count):
    mac = lambda key, message: hmac.new(key, message, hashlib.sha256).digest()
    k, v = bytes(32), b'\x01' * 32  # b, c
    for step in (b'\x00', b'\x01'):  # d to g
        k = mac(k, v + step + secret + digest)
        v = mac(k, v)
    for _ in range(count):  # h
        v = mac(k, v)
        yield v
        k = mac(k, v + b'\x00')
        v = mac(k, v)


print('# Made by gen/nonces.py, with Python\'s hmac')
for i in range(20):
    secret, digest = (hashlib.sha256(f'diamondback {what} {i}'.encode()).digest() for what in ('secret', 'digest'))
    print(secret.hex(), digest.hex(), *(candidate.hex() for candidate in candidates(secret, digest, 4)))
