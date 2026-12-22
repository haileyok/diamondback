#!/usr/bin/env python3
"""Writes vectors/cipher/signatures.txt: signatures of version 4 that botocore makes, the library below Amazon's own client for Python.

    tools/backup/signatures.py > vectors/cipher/signatures.txt

A line has the method, the URL, the region, the names of the key and the key, the time, the SHA-256 of the body, and the signature.
"""

import datetime
import hashlib
import unittest.mock

import botocore.auth
from botocore.awsrequest import AWSRequest
from botocore.credentials import Credentials

KEYS = ("an-access-key", "a/secret+with+forty/characters/more/less")
CASES = [
    ("PUT", "https://s3.eu-central-1.amazonaws.com/some-bucket/log/00000001/0000000100000000-0000000100001000-01a29af1f0fb", "eu-central-1", b"body"),
    ("GET", "https://some-bucket.s3.us-east-1.amazonaws.com/things/ab/0123456789abcdef0123456789abcd-00000000-00000001", "us-east-1", b""),
    ("GET", "https://some-bucket.s3.us-east-1.amazonaws.com/?list-type=2&max-keys=1000&prefix=server%2Flog%2F00000001%2F&start-after=server%2Flog%2F00000001%2F0000000100000000", "us-east-1", b""),
    ("GET", "http://127.0.0.1:9000/some-bucket?list-type=2&max-keys=1000&prefix=claims%2F", "auto", b""),
    ("DELETE", "http://minio.lan:9000/some-bucket/a/b_c.d/lists/00000001/x", "garage", b""),
]


def main():
    for number, (method, url, region, body) in enumerate(CASES):
        now = datetime.datetime(2026, 12, 22, 3, 12, number, tzinfo=datetime.timezone.utc)
        digest = hashlib.sha256(body).hexdigest()
        request = AWSRequest(method=method, url=url, data=body)
        with unittest.mock.patch("botocore.auth.get_current_datetime", lambda remove_tzinfo=True: now.replace(tzinfo=None) if remove_tzinfo else now):
            botocore.auth.S3SigV4Auth(Credentials(*KEYS), "s3", region).add_auth(request)
        signed = request.headers["Authorization"]
        assert "SignedHeaders=host;x-amz-content-sha256;x-amz-date," in signed, signed
        assert request.headers["X-Amz-Content-SHA256"] == digest, request.headers["X-Amz-Content-SHA256"]
        print(method, url, region, *KEYS, request.headers["X-Amz-Date"], digest, signed.rsplit("Signature=", 1)[1])


main()
