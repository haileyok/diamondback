#!/usr/bin/env python3
"""For each number, name and list that http's parsers take: one at its limit, one just above and one far above, and what has to come back.

    CPUS=0-3 tools/net/attack/boxed.sh SERVER PDS tools/net/attack/{edges,twins}.py -- python3 ./edges.py ./SERVER PDS

SERVER is the fuzzer (fuzz.rs, which has its server in it), or the `server` that compiled.sh makes. PDS is a build of diamondback, for the one parser that only it
uses, of the address that the proxy in front names. What is expected stands here by hand, from the comments that
say what is refused, and not from what a server did. A request is followed by a second one, whose answer shows that the first ended where it should. Each goes
once in one piece and once in several. Prints a table and what was wrong. Exit status 0 if nothing was.

It is there because the random tools have blind spots of this kind. They send a length of more than 14 digits by a rare accident only, and never 256
fields of one name, where a counter of 8 bits would be back at 0.
"""

import random
import re
import socket
import struct
import subprocess
import sys
import threading
import time

import twins

HEAD, FIELDS = 20 * 1024, 1000  # ServerOptions::new
UPSTREAM_HEAD = 64 * 1024  # upstream.rt
PLACE = 8 * 1024  # body.rt: bytes that aren't data, in one place
UNWANTED = 256 * 1024  # connection.rt
PARAMETERS = 1000  # serving.rt

NEXT = b"GET /hello?id=next HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"
AFTER = (200, b"hello")
HOST = b"Host: a\r\n"


def get(target=b"/hello", fields=b"", host=HOST, version=b"HTTP/1.1", method=b"GET", body=b""):
    return method + b" " + target + b" " + version + b"\r\n" + host + fields + b"\r\n" + body


def post(target, fields, body=b"hello"):
    return get(target, fields, method=b"POST", body=body)


def length(text):
    return b"Content-Length: " + (text if isinstance(text, bytes) else b"%d" % text) + b"\r\n"


def filled(size, before, after):
    """`before`, as many `x` as it takes for `size` bytes, and `after`"""
    return before + b"x" * (size - len(before) - len(after)) + after


CHUNKED = b"Transfer-Encoding: chunked\r\n"
ONE = b"5\r\nhello\r\n0\r\n\r\n"
OK, ECHO = [(200, b"hello"), AFTER], [(200, b"hello"), AFTER]


def no(status):
    return [(status, None)]


# A short body that is refused is read past, for the sake of the request after it.
def too_much(size):
    return [(413, None), AFTER] if size <= UNWANTED else no(413)


def requests():
    """What, the limit, and pairs of bytes and the answers to them"""
    head = lambda size: filled(size, b"GET /hello HTTP/1.1\r\nHost: a\r\nX: ", b"\r\n\r\n")
    yield "bytes of a head, in a field", HEAD, [(head(HEAD), OK), (head(HEAD + 1), no(431)), (head(300_000), no(431))]
    head = lambda size: filled(size, b"GET /hello?", b" HTTP/1.1\r\nHost: a\r\n\r\n")
    yield "bytes of a head, in its target", HEAD, [(head(HEAD), OK), (head(HEAD + 1), no(431)), (head(300_000), no(431))]
    yield "bytes of a head, in its method", HEAD, [(filled(HEAD, b"", b" /hello HTTP/1.1\r\nHost: a\r\n\r\n"), OK), (filled(HEAD + 1, b"", b" /hello HTTP/1.1\r\nHost: a\r\n\r\n"), no(431)), (b"G" * 300_000, no(431))]
    yield "fields", FIELDS, [(get(fields=b"a:\r\n" * it), OK if it < FIELDS else no(431)) for it in (FIELDS - 1, FIELDS, 5000)]
    yield "digits of a length", 15, [(post(b"/drop", length(b"9" * 15)), [(200, b"dropped")]), (post(b"/drop", length(b"1" + b"0" * 15)), no(400)),
        (post(b"/drop", length(2**64 + 5)), no(400)), (post(b"/drop", length(b"9" * 5000)), no(400))]  # fmt: skip
    yield "a length that isn't a plain number", "5", [(post(b"/echo", length(b"5")), ECHO)] + [(post(b"/echo", length(it)), no(400)) for it in
        (b"05", b"000000000000000000005", b"+5", b"-5", b"5.0", b"5 5", b"5,5", b"0x5", b"5e0", b"", b"\xd9\xa5")]  # fmt: skip
    # 256 of them bring a counter of 8 bits back to 0, and 257 to 1.
    yield "Content-Length, how often", 1, [(post(b"/echo", length(5) * it), ECHO if it == 1 else no(400)) for it in (1, 2, 256, 257, 900)]
    yield "Transfer-Encoding, how often", 1, [(post(b"/echo", CHUNKED * it, ONE), ECHO if it == 1 else no(501)) for it in (1, 2, 256, 257, 700)]
    yield "both of them", 0, [(post(b"/echo", CHUNKED + length(5) * it, ONE), no(400)) for it in (1, 256, 257)]
    yield "Host, how often", 1, [(get(host=HOST * it), OK if it == 1 else no(400)) for it in (0, 1, 2, 256, 257, 900)]
    yield "bytes of Host", "none", [(get(host=b"Host: " + b"h" * it + b"\r\n"), OK) for it in (0, 1, 255, 256, 20_000)]
    yield "HTTP's version", "1.1", [(get(version=b"HTTP/1.1"), OK)] + [(get(version=b"HTTP/" + it), no(505)) for it in (b"1.2", b"1.9", b"2.0", b"0.9", b"9.9")] + [
        (get(version=b"HTTP/" + it), no(400)) for it in (b"1.10", b"11.1", b"1.", b"1", b"1" * 5000, b"")]  # fmt: skip
    yield "letters of a method", "none", [(get(method=it), OK) for it in (b"G", b"DELETE", b"OPTIONS", b"OPTIONSX", b"GET" + b"X" * 256, b"HEAD" + b"X" * 256, b"M" * 20_000)]
    # The name's length is looked at first, so one that is 256 longer might pass for the short one.
    yield "letters of a field's name", "none", [(post(b"/echo", b"Content-Length: 5\r\n"), ECHO)] + [(get(b"/echo", b"Content-Length" + b"h" * it + b": 5\r\n"), [(200, b""), AFTER]) for it in (1, 256, 65_536 - 48_000)]
    yield "Transfer-Encoding with a longer name", "none", [(get(b"/echo", b"Transfer-Encoding" + b"g" * it + b": chunked\r\n"), [(200, b""), AFTER]) for it in (1, 256, 18_000)]
    closed = [(200, b"hello")]
    yield "names in Connection", "none", [(get(fields=b"Connection: " + it + b"\r\n"), closed) for it in (b"close", b"a, close", b"," * 256 + b"close", b"a," * 9_000 + b"close", b"b" * 18_000 + b",close")] + [
        (get(fields=b"Connection: " + b"b" * 256 + b"close\r\n"), OK)]  # fmt: skip
    yield "Connection, how often", "none", [(get(fields=b"Connection: a\r\n" * it + b"Connection: close\r\n"), closed) for it in (0, 1, 255, 256, 900)]
    waits = [(100, b""), *ECHO]
    yield "Expect, how often", "none", [(post(b"/echo", b"Expect: 100-continue\r\n" * it + length(5)), waits if it else ECHO) for it in (0, 1, 2, 256, 700)]
    yield "Expect, what", "100-continue", [(post(b"/echo", b"Expect: " + it + b"\r\n" + length(5)), no(417)) for it in (b"100-continue2", b"", b"1" * 10_000)]

    pairs = lambda before: (b"/hello?" + b"a&" * before + b"id=there", b"there" if before < PARAMETERS else b"none")
    yield "pairs of a query (those after are left out)", PARAMETERS, [(get(pairs(it)[0]), [(200, b"hello", pairs(it)[1]), AFTER]) for it in (0, PARAMETERS - 1, PARAMETERS, 9_000)]
    yield "digits after a % in a path", 2, [(get(b"/hell%6f"), OK), (get(b"/hell%6"), no(400)), (get(b"/hello%"), no(400)), (get(b"/hell%6g"), no(400)), (get(b"/" + b"%61" * 6_000), [(404, b""), AFTER]), (get(b"/" + b"%" * 18_000), no(400))]
    yield "digits after a % in a query", 2, [(get(b"/hello?id=" + it), [(200, b"hello", said), AFTER]) for it, said in
        ((b"%41", b"A"), (b"%4", b"%4"), (b"%", b"%"), (b"%4g", b"%4g"), (b"%%41", b"%A"), (b"%41" * 6_000, b"A" * 6_000))]  # fmt: skip

    yield "digits of a chunk's size", 8, [(post(b"/echo", CHUNKED, b"0" * (it - 1) + ONE), ECHO if it <= 8 else no(400)) for it in (1, 8, 9, 16, 17, 5000)]
    yield "a chunk's size", "ffffffff", [(post(b"/upload?most=5", CHUNKED, it + b"\r\nhello"), [(200, b"enough")]) for it in (b"7fffffff", b"80000000", b"ffffffff", b"FFFFFFFF")] + [
        (post(b"/echo", CHUNKED, it + b"\r\nhello\r\n0\r\n\r\n"), no(400)) for it in (b"100000000", b"100000005", b"8000000000000005", b"10000000000000005", b"-5", b"+5", b"0x5", b"")]  # fmt: skip
    # RFC 9112's grammar allows blanks before the `;`. We refuse them on purpose, as Node and Go do (docs/SURFACE.md)
    yield "blanks around a chunk's size", 0, [(post(b"/echo", CHUNKED, it + b"\r\nhello\r\n0\r\n\r\n"), ECHO if it == b"5;x" else no(400)) for it in (b"5;x", b"5 ;x", b"5\t;x", b"5" + b" " * 256 + b";x", b"5 ", b" 5")]
    # What stands before the data, with the digit, the `;` and CRLF
    before = lambda size: (post(b"/echo", CHUNKED, filled(size, b"5;", b"\r\n") + b"hello\r\n0\r\n\r\n"), ECHO if size <= PLACE else no(400))
    yield "bytes of an extension", PLACE, [before(it) for it in (PLACE, PLACE + 1, 300_000)]
    # What stands after them: CRLF, the last chunk, the fields and CRLF
    after = lambda size: (post(b"/echo", CHUNKED, b"5\r\nhello" + filled(size, b"\r\n0\r\nx:", b"\r\n\r\n")), ECHO if size <= PLACE else no(400))
    yield "bytes of trailing fields", PLACE, [after(it) for it in (PLACE, PLACE + 1, 300_000)]
    count = (PLACE - 7) // 3
    after = lambda many: (post(b"/echo", CHUNKED, b"5\r\nhello\r\n0\r\n" + b"x:\r\n" * many + b"\r\n"), ECHO if many * 4 + 7 <= PLACE else no(400))
    yield "trailing fields", (PLACE - 7) // 4, [after(it) for it in (0, (PLACE - 7) // 4, (PLACE - 7) // 4 + 1, 80_000)]

    yield "bytes of a body that is gathered", "max", [(post(b"/echo?max=5", length(it), b"x" * min(it, 1000)), [(200, b"x" * it), AFTER] if it <= 5 else too_much(it)) for it in (0, 5, 6, 10**14)] + [
        (post(b"/echo?max=18446744073709551615", length(5)), ECHO)]  # fmt: skip
    yield "bytes of chunks that are gathered", "max", [(post(b"/echo?max=5", CHUNKED, b"%x\r\n" % it + b"x" * it + b"\r\n0\r\n\r\n"), [(200, b"x" * it), AFTER] if it <= 5 else no(413)) for it in (5, 6, 90_000)]
    yield "bytes of a body that nobody wants", UNWANTED, [(post(b"/refuse", length(it), b"x" * min(it, 300_000)), [(401, b"no"), AFTER] if it <= UNWANTED else no(401)) for it in (UNWANTED, UNWANTED + 1, 10**14)]


KEY = b"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
UPGRADE = b"Connection: Upgrade\r\nUpgrade: websocket\r\n"
EVENTS = b"/events?n=1000000&piece=1&waits=1"
# RFC 6455's own example
ACCEPT = b"s3pPLMBiTxaQ9kYGzzhZRbK+xOo="


def handshakes():
    ask = lambda version, key: get(EVENTS, UPGRADE + version + key)
    version = lambda it: b"Sec-WebSocket-Version: " + it + b"\r\n"
    key = lambda it: b"Sec-WebSocket-Key: " + it + b"\r\n"
    # Reply::upgrade says so: a 400 for a handshake that isn't one.
    bad = [(400, None), AFTER]
    yield "WebSocket's version", 13, [(ask(version(b"13"), KEY), [(101, None)])] + [(ask(it, KEY), bad) for it in (version(b"12"), version(b"14"), version(b"130"), version(b"269"), version(b"13" * 5000), b"")]
    yield "characters of a key", 24, [(ask(version(b"13"), KEY), [(101, None)])] + [(ask(version(b"13"), it), bad) for it in
        (key(b"dGhlIHNhbXBsZSBub25jZQ="), key(b"dGhlIHNhbXBsZSBub25jZQ==="), key(b"dGhlIHNhbXBsZSBub25jZQ=A"), key(b"A" * 18_000), KEY * 2, KEY * 257, b"")]  # fmt: skip


def frame(first, payload, form=None, claims=None):
    """A client's frame. `form` is how many bytes its length takes (0, 2 or 8), and `claims` a length that isn't the payload's."""
    size = len(payload) if claims is None else claims
    form = (0 if size < 126 else 2 if size < 65536 else 8) if form is None else form
    head = bytes([first, 0x80 | (size if form == 0 else 126 if form == 2 else 127)])
    head += b"" if form == 0 else struct.pack(">H" if form == 2 else ">Q", size)
    return head + b"\1\2\3\4" + bytes(it ^ (1, 2, 3, 4)[i & 3] for i, it in enumerate(payload))


PING = frame(0x89, b"there?")
GOOD = ([b"there?"], None)
BAD = ([], 1002)


def frames():
    """What a client says after the handshake, and the pongs and the close code that have to come"""
    data = lambda size, form=None: frame(0x82, b"d" * size, form) + PING
    yield "a length in one byte", 125, [(data(0), GOOD), (data(125), GOOD)]
    yield "a length in two more", "126 to 65535", [(data(126), GOOD), (data(65535), GOOD), (data(125, 2), BAD), (data(0, 2), BAD)]
    yield "a length in eight more", "65536 to 2^63 - 1", [(data(65536), GOOD), (data(200_000), GOOD), (data(65535, 8), BAD), (data(0, 8), BAD)]
    # All that follows belongs to the frame, so there is no pong.
    yield "a length that nothing has", "2^63 - 1", [(frame(0x82, b"", 8, it) + PING, ([], None)) for it in (2**31, 2**32 + 6, 2**32, 2**62, 2**63 - 1)] + [
        (frame(0x82, b"", 8, it) + PING, BAD) for it in (2**63, 2**63 + 6, 2**64 - 1)]  # fmt: skip
    yield "a ping's bytes", 125, [(frame(0x89, b"p" * it), ([b"p" * it], None) if it <= 125 else BAD) for it in (0, 125, 126, 70_000)] + [(frame(0x89, b"", 8, 2**62), BAD)]
    yield "frames of one message", "none", [(frame(0x02, b"d") + frame(0x00, b"") * it + frame(0x80, b"end") + PING, GOOD) for it in (0, 1, 255, 256, 50_000)]
    yield "a kind of frame", "0 to 2, 8 to 10", [(frame(0x80 | it, b"d") + PING, BAD) for it in (3, 7, 11, 15)] + [(frame(0x80 | bit | 2, b"d") + PING, BAD) for bit in (16, 32, 64)] + [(frame(9, b"d"), BAD)]
    said = lambda code: struct.pack(">H", code)
    yield "a close code", "1000 to 1003, 1007 to 1014, 3000 to 4999", [(frame(0x88, said(it)), ([], it)) for it in (1000, 1003, 1007, 1014, 3000, 4999)] + [
        (frame(0x88, said(it)), BAD) for it in (0, 999, 1004, 1005, 1006, 1015, 2999, 5000, 65535)]  # fmt: skip
    yield "a close frame's bytes", "0, 2 to 125", [(frame(0x88, b""), ([], 1000)), (frame(0x88, b"\3"), BAD), (frame(0x88, said(1000) + b"r" * 123), ([], 1000)), (frame(0x88, said(1000) + b"r" * 124), BAD), (frame(0x88, said(1000) + b"r" * 70_000), BAD)]


MALFORMED, TOO_LARGE = [(502, b"Malformed"), AFTER], [(502, b"TooLarge"), AFTER]
THROUGH = [(200, b"hello"), AFTER]


def answers():
    """What an upstream says to `/through?to=/NUMBER`, a part of the query, and what our client gets"""
    head = lambda size, status=b"200 OK": filled(size, b"HTTP/1.1 " + status + b"\r\nContent-Length: 5\r\nX: ", b"\r\n\r\n")
    say = lambda fields=length(5), body=b"hello", status=b"200 OK", version=b"HTTP/1.1": version + b" " + status + b"\r\n" + fields + b"\r\n" + body
    yield "bytes of a head", UPSTREAM_HEAD, [(head(it) + b"hello", b"", THROUGH if it <= UPSTREAM_HEAD else MALFORMED) for it in (UPSTREAM_HEAD, UPSTREAM_HEAD + 1, 1_000_000)]
    yield "fields", FIELDS, [(say(length(5) + b"a:\r\n" * it), b"", THROUGH if it < FIELDS else MALFORMED) for it in (FIELDS - 1, FIELDS, 16_000)]
    yield "a status", "100 to 999", [(say(status=it), b"", [(int(it[:3]), b"hello"), AFTER]) for it in (b"200", b"200 ", b"599 x", b"600 x", b"999 x")] + [
        (say(status=it), b"", MALFORMED) for it in (b"099 x", b"000 x", b"1000 x", b"20 x", b"2000", b"", b"2" * 5000, b"-20 x", b"+20 x")]  # fmt: skip
    yield "bytes of a reason", "none", [(say(status=b"200 " + b"r" * it), b"", THROUGH) for it in (0, 255, 256, 60_000)]
    yield "HTTP's version", "1.1", [(say(version=b"HTTP/" + it), b"", THROUGH if it in (b"1.1", b"1.0") else MALFORMED) for it in (b"1.0", b"1.1", b"1.2", b"2.0", b"1.10", b"11.1")]
    yield "digits of a length", 15, [(say(length(b"9" * 15)), b"&gather=100", TOO_LARGE)] + [(say(length(it)), b"&gather=100", MALFORMED) for it in (b"1" + b"0" * 15, b"%d" % (2**64 + 5), b"9" * 5000, b"05", b"")]
    yield "Content-Length, how often", 1, [(say(length(5) * it), b"", THROUGH if it == 1 else MALFORMED) for it in (1, 2, 256, 257, 900)]
    yield "Transfer-Encoding, how often", 1, [(say(CHUNKED * it, ONE), b"", THROUGH if it == 1 else MALFORMED) for it in (1, 2, 256, 257, 900)]
    yield "digits of a chunk's size", 8, [(say(CHUNKED, b"0" * (it - 1) + ONE), b"&gather=100", THROUGH if it <= 8 else MALFORMED) for it in (8, 9, 17, 5000)] + [
        (say(CHUNKED, b"10000000000000005\r\nhello\r\n0\r\n\r\n"), b"&gather=100", MALFORMED)]  # fmt: skip
    yield "blanks around a chunk's size", 0, [(say(CHUNKED, it + b"\r\nhello\r\n0\r\n\r\n"), b"&gather=100", THROUGH if it == b"5;x" else MALFORMED) for it in (b"5;x", b"5 ;x", b"5\t;x", b"5" + b" " * 256 + b";x", b"5 ", b" 5")]
    yield "bytes of an extension", PLACE, [(say(CHUNKED, filled(it, b"5;", b"\r\n") + b"hello\r\n0\r\n\r\n"), b"&gather=100", THROUGH if it <= PLACE else MALFORMED) for it in (PLACE, PLACE + 1, 300_000)]
    early = lambda size: filled(size, b"HTTP/1.1 103 E\r\nX: ", b"\r\n\r\n")
    yield "bytes of the heads before the answer", UPSTREAM_HEAD, [(early(UPSTREAM_HEAD) + say(), b"", THROUGH), (early(UPSTREAM_HEAD - 30) + early(30) + say(), b"", THROUGH), (early(UPSTREAM_HEAD - 30) + early(31) + say(), b"", MALFORMED), (early(60_000) * 20 + say(), b"", MALFORMED)]
    yield "bytes that are gathered", "gather", [(say(length(it), b"x" * min(it, 1000)), b"&gather=5", [(200, b"x" * it), AFTER] if it <= 5 else TOO_LARGE) for it in (0, 5, 6, 10**14)] + [
        (say(CHUNKED, b"%x\r\n" % it + b"x" * it + b"\r\n0\r\n\r\n"), b"&gather=5", [(200, b"x" * it), AFTER] if it <= 5 else TOO_LARGE) for it in (5, 6, 90_000)]  # fmt: skip


def addresses():
    """What the proxy in front says of the client. Whoever has no address gets a 400 from the PDS."""
    name = b"CF-Connecting-IP: "
    ask = lambda fields: get(b"/xrpc/com.atproto.server.describeServer", fields)
    good = [(200, None), (200, None)]
    bad = [(400, None), (200, None)]
    row = lambda goods, bads: [(ask(name + it + b"\r\n"), good) for it in goods] + [(ask(name + it + b"\r\n"), bad) for it in bads]
    yield "a number of an IPv4 address", "0 to 255", row([b"0.0.0.0", b"255.255.255.255", b" 1.2.3.4 "], [b"256.1.1.1", b"1.1.1.256", b"1.1.1.260", b"4294967297.1.1.1", b"1.1.1." + b"1" * 5000, b"01.1.1.1", b"-1.1.1.1", b"0x1.1.1.1", b"1..1.1"])
    yield "numbers of an IPv4 address", 4, row([b"1.2.3.4"], [b"1.2.3", b"1.2.3.4.5", b"16909060", b"1." * 5000 + b"1", b"1.2.3.4.", b"", b"1.2.3.4:80", b"1.2.3.4, 1.2.3.4"])
    yield "digits of a part of an IPv6 address", 4, row([b"2001:db8:ffff::1", b"2001:DB8:0001::1"], [b"2001:db8:10000::1", b"2001:db8:00001::1", b"2001:db8:" + b"f" * 5000 + b"::1", b"2001:db8:g::1"])
    yield "parts of an IPv6 address", 8, row([b"1:2:3:4:5:6:7:8", b"::", b"::1", b"1::", b"1:2:3:4:5:6:7::", b"::ffff:1.2.3.4", b"1:2:3:4:5:6:1.2.3.4"],
        [b"1:2:3:4:5:6:7", b"1:2:3:4:5:6:7:8:9", b"1:2:3:4:5:6:7:8::", b"1:" * 5000 + b"1", b"1::2::3", b":::", b"::1%lo", b"[::1]", b"1:2:3:4:5:6:7:1.2.3.4", b"::1.2.3.256"])  # fmt: skip
    yield "the header, how often", 1, [(ask((name + b"1.2.3.4\r\n") * it), good if it == 1 else bad) for it in (0, 1, 2, 256, 257, 600)]


# ---- Running them


def in_pieces(stream, data, chance):
    """All at once, or cut at up to five places. The other side may close before it has read all."""
    cuts = sorted(chance.randrange(len(data) + 1) for _ in range(chance.randint(1, 5))) if chance else []
    try:
        for a, b in zip([0, *cuts], [*cuts, len(data)]):
            stream.sendall(data[a:b])
            if chance:
                time.sleep(0.003)
    except OSError:
        pass


def read_answers(got):
    """Every answer in `got` as a status, a body and X-Id"""
    out, at = [], 0
    while at < len(got):
        end = got.find(b"\r\n\r\n", at)
        if end < 0:
            return out + [("half an answer", got[at : at + 100])]
        head = got[at:end]
        status, at = int(head[9:12]), end + 4
        size = re.search(rb"\r\ncontent-length: (\d+)", head, re.I)
        name = re.search(rb"\r\nx-id: ([^\r]*)", head, re.I)
        if status < 200:
            body = b""
        elif re.search(rb"\r\ntransfer-encoding: chunked", head, re.I):
            body = b""
            while (line := got.find(b"\r\n", at)) > 0:
                many, at = int(got[at:line], 16), line + 2
                body, at = body + got[at : at + many], at + many + 2
                if many == 0:
                    break
        else:
            body = got[at : at + int(size[1])] if size else got[at:]
            at += len(body)
        out.append((status, body, name[1] if name else b""))
        if status == 101:
            return out
    return out


def talk(address, data, chance):
    with socket.create_connection(address, 20) as stream:
        sender = threading.Thread(target=in_pieces, args=(stream, data, chance))
        sender.start()
        got = b""
        try:
            while more := stream.recv(65536):
                got += more
                if got.startswith(b"HTTP/1.1 101 ") and b"\r\n\r\n" in got:
                    break
        except OSError as error:
            got += b"HTTP/1.1 000 %s\r\n\r\n" % type(error).__name__.encode()
        stream.settimeout(0.001)
        sender.join()
    return read_answers(got)


def fits(found, wanted):
    return len(found) == len(wanted) and all(it[0] == want[0] and (want[1] is None or it[1] == want[1]) and (len(want) < 3 or it[2] == want[2]) for it, want in zip(found, wanted))


def listen_to(address, data, wanted, chance):
    """The pongs and the close code after `data`. Where neither has to come, it waits for a third of a second."""
    with socket.create_connection(address, 20) as stream:
        stream.sendall(get(EVENTS, UPGRADE + b"Sec-WebSocket-Version: 13\r\n" + KEY))
        got = b""
        while b"\r\n\r\n" not in got:
            got += stream.recv(4096)
        if b"\r\nSec-WebSocket-Accept: " + ACCEPT not in got:
            return "no handshake", got[:200]
        sender = threading.Thread(target=in_pieces, args=(stream, data, chance))
        sender.start()
        got = got.split(b"\r\n\r\n", 1)[1]
        pongs, code, ends = [], None, time.monotonic() + (10 if wanted != ([], None) else 0.35)
        while code is None and time.monotonic() < ends and not (pongs and wanted[1] is None and len(pongs) >= len(wanted[0])):
            try:
                more = stream.recv(65536)
            except OSError:
                break
            if not more:
                break
            got += more
            # No frame that comes here is longer than 125 bytes.
            while len(got) >= 2 and len(got) >= 2 + got[1]:
                kind, payload, got = got[0], got[2 : 2 + got[1]], got[2 + got[1] :]
                if kind == 0x8A:
                    pongs.append(payload)
                elif kind == 0x88:
                    code = struct.unpack(">H", payload[:2])[0]
                    break
        stream.settimeout(0.001)
        stream.shutdown(socket.SHUT_RDWR) if code is None else None
        sender.join()
        return pongs, code


SAYS = []


def upstream(listener):
    def one(stream):
        with stream:
            got = b""
            while True:
                while b"\r\n\r\n" not in got:
                    more = stream.recv(65536)
                    if not more:
                        return
                    got += more
                head, got = got.split(b"\r\n\r\n", 1)
                number, cut = map(int, re.search(rb"/(\d+)\.(\d+) ", head).groups())
                in_pieces(stream, SAYS[number], random.Random(number) if cut else None)
                # Whatever an answer left behind mustn't come to the next one.
                stream.shutdown(socket.SHUT_WR)
                while stream.recv(65536):
                    pass
                return

    def guarded(stream):
        try:
            one(stream)
        except OSError:
            pass

    while True:
        threading.Thread(target=guarded, args=(listener.accept()[0],), daemon=True).start()


def main():
    listener = socket.create_server(("127.0.0.1", 0))
    threading.Thread(target=upstream, args=(listener,), daemon=True).start()
    process = subprocess.Popen([sys.argv[1], "serve", str(listener.getsockname()[1]), str(512 << 20)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    host, port = process.stdout.readline().decode().strip().rsplit(":", 1)
    address, cases, wrong = (host, int(port)), 0, 0

    def row(part, what, limit, results):
        nonlocal cases, wrong
        bad = [it for it in results if it]
        cases, wrong = cases + len(results), wrong + len(bad)
        print(f"{part:9} | {what:44} | {str(limit):42} | {len(results) // 2} | {'WRONG' if bad else 'right'}", flush=True)
        for sent, wanted, found in bad:
            print(f"    WRONG: {len(sent)} bytes, {sent[:70]!r} .. {sent[-40:]!r}\n        wanted {str(wanted)[:200]}\n        found  {str(found)[:300]}")
        if process.poll() is not None:
            print(f"the server has ended: {process.poll()}")
            sys.exit(1)

    print(f"{'part':9} | {'what':44} | {'limit':42} | cases")
    for part, table in (("request", requests()), ("handshake", handshakes())):
        for what, limit, pairs in table:
            results = []
            for number, (data, wanted) in enumerate(pairs):
                for chance in (None, random.Random(number)):
                    found = talk(address, data + NEXT, chance)
                    results.append(None if fits(found, wanted) else (data, wanted, found))
            row(part, what, limit, results)
    for what, limit, pairs in frames():
        results = []
        for number, (data, wanted) in enumerate(pairs):
            for chance in (None, random.Random(number)):
                found = listen_to(address, data, wanted, chance)
                results.append(None if found == wanted else (data, wanted, found))
        row("frame", what, limit, results)
    for what, limit, triples in answers():
        results = []
        for data, query, wanted in triples:
            SAYS.append(data)
            for cut in (0, 1):
                found = talk(address, get(b"/through?to=/%d.%d" % (len(SAYS) - 1, cut) + query) + NEXT, None)
                results.append(None if fits(found, wanted) else (data, wanted, found))
        row("answer", what, limit, results)
    if len(sys.argv) > 2:
        twins.MORE = {"CLIENT_HEADER": "CF-Connecting-IP"}
        pds = twins.Twin(sys.argv[2], 3000, 3001)
        health = b"GET /xrpc/_health HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"
        for what, limit, pairs in addresses():
            results = []
            for number, (data, wanted) in enumerate(pairs):
                for chance in (None, random.Random(number)):
                    found = talk(("127.0.0.1", 3000), data + health, chance)
                    results.append(None if fits(found, wanted) else (data, wanted, found))
            row("client", what, limit, results)
        if not pds.is_there():
            print(f"the PDS has ended: {pds.process.returncode}")
            wrong += 1
        pds.process.terminate()
        if pds.process.wait(30) != 0:
            print(f"the PDS ended with {pds.process.returncode}")
            wrong += 1
    # So many there were when this was written.
    if cases < (700 if len(sys.argv) > 2 else 600):
        print("WRONG: some of the cases are missing")
        wrong += 1
    print(f"{cases} cases, {wrong} wrong")
    process.stdin.close()
    if process.wait(20) != 0:
        print(f"the server ended with {process.returncode}")
        wrong += 1
    sys.exit(wrong > 0)


if __name__ == "__main__":
    main()
