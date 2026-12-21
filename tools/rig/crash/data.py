"""DAG-CBOR, CIDs, CAR files and trees, as far as crash.py needs them. Written from the specifications, so that the server isn't checked with its own code."""

import base64
import hashlib
import os

RAW, CBOR = b"\x01\x55\x12\x20", b"\x01\x71\x12\x20"


class Bad(Exception):
    """Bytes that aren't what they should be."""


def cid_text(cid):
    return "b" + base64.b32encode(cid).decode().lower().rstrip("=")


def cid_bytes(text):
    if not text.startswith("b"):
        raise Bad(f"{text} is no CID in base32")
    return base64.b32decode(text[1:].upper() + "=" * (-(len(text) - 1) % 8))


def cid_of(kind, block):
    return kind + hashlib.sha256(block).digest()


def head(major, value):
    if value < 24:
        return bytes([major << 5 | value])
    for size, code in ((1, 24), (2, 25), (4, 26), (8, 27)):
        if value < 1 << (8 * size):
            return bytes([major << 5 | code]) + value.to_bytes(size, "big")
    raise Bad("a number that is too large")


def encode(value):
    """What a record is stored as: `value` is JSON in atproto's form, where {"$link": cid} is a CID. A string of bytes may be one here."""
    if value is None or value is True or value is False:
        return {None: b"\xf6", True: b"\xf5", False: b"\xf4"}[value]
    if isinstance(value, int):
        return head(0, value) if value >= 0 else head(1, -1 - value)
    if isinstance(value, str):
        text = value.encode()
        return head(3, len(text)) + text
    if isinstance(value, bytes):
        return head(2, len(value)) + value
    if isinstance(value, list):
        return head(4, len(value)) + b"".join(encode(item) for item in value)
    if value.keys() == {"$link"}:
        cid = cid_bytes(value["$link"])
        return b"\xd8\x2a" + head(2, len(cid) + 1) + b"\0" + cid
    members = sorted((key.encode(), item) for key, item in value.items())
    members.sort(key=lambda member: len(member[0]))
    return head(5, len(members)) + b"".join(head(3, len(key)) + key + encode(item) for key, item in members)


def decode_at(data, at):
    first = data[at]
    major, value = first >> 5, first & 31
    at += 1
    if value >= 24:
        if value > 27:
            raise Bad(f"a CBOR head {first:#x}")
        size = 1 << (value - 24)
        if major == 7:
            raise Bad("a float")
        value = int.from_bytes(data[at : at + size], "big")
        at += size
    if major == 0:
        return value, at
    if major == 1:
        return -1 - value, at
    if major in (2, 3):
        end = at + value
        if end > len(data):
            raise Bad("a string over the end")
        piece = bytes(data[at:end])
        return (piece if major == 2 else piece.decode()), end
    if major == 4:
        items = []
        for _ in range(value):
            item, at = decode_at(data, at)
            items.append(item)
        return items, at
    if major == 5:
        members = {}
        for _ in range(value):
            key, at = decode_at(data, at)
            members[key], at = decode_at(data, at)
        return members, at
    if major == 6:
        item, at = decode_at(data, at)
        if value != 42 or item[:1] != b"\0":
            raise Bad(f"a tag {value}")
        return Cid(item[1:]), at
    return {20: False, 21: True, 22: None}[value], at


class Cid(bytes):
    """A link, to tell it from a string of bytes."""


def decode(data):
    value, end = decode_at(data, 0)
    if end != len(data):
        raise Bad("something behind the value")
    return value


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        value |= (byte & 127) << shift
        at += 1
        shift += 7
        if byte < 128:
            return value, at


def read_car(data):
    """The roots, and the blocks by CID. Every block is checked against its CID."""
    size, at = varint(data, 0)
    header = decode(data[at : at + size])
    at += size
    blocks = {}
    while at < len(data):
        size, at = varint(data, at)
        end = at + size
        if end > len(data):
            raise Bad("the CAR ends within a block")
        cid, block = bytes(data[at : at + 36]), bytes(data[at + 36 : end])
        if cid_of(cid[:4], block) != cid:
            raise Bad(f"the block of {cid_text(cid)} is another one")
        blocks[cid] = block
        at = end
    return [bytes(root) for root in header["roots"]], blocks


def walk(blocks, root):
    """The records of the tree with this root, as {key: CID}."""
    found, last = {}, b""
    stack = [("node", root)]
    while stack:
        kind, *what = stack.pop()
        if kind == "record":
            key, cid = what
            if key <= last:
                raise Bad(f"the key {key} comes after {last}")
            if cid not in blocks:
                raise Bad(f"the record {key} isn't in the CAR")
            last = key
            found[key.decode()] = cid_text(cid)
            continue
        if what[0] not in blocks:
            raise Bad(f"the tree's node {cid_text(what[0])} isn't in the CAR")
        node = decode(blocks[what[0]])
        key, parts = b"", []
        if node["l"] is not None:
            parts.append(("node", bytes(node["l"])))
        for entry in node["e"]:
            key = key[: entry["p"]] + entry["k"]
            parts.append(("record", key, bytes(entry["v"])))
            if entry["t"] is not None:
                parts.append(("node", bytes(entry["t"])))
        stack.extend(reversed(parts))
    return found


def layer(key):
    """In which one of the tree the key has its place: half of the zero bits at the begin of its hash."""
    digest = hashlib.sha256(key.encode()).digest()
    return (256 - int.from_bytes(digest, "big").bit_length()) // 2


def tree(records, height, nodes):
    """The link to the node of this layer that has these records under it. It and all below it go to `nodes`."""
    parts, entries = [[]], []
    for record in records:
        if layer(record[0]) == height:
            entries.append(record)
            parts.append([])
        else:
            parts[-1].append(record)
    links = [tree(part, height - 1, nodes) if part else None for part in parts]
    last, content = "", []
    for (key, cid), link in zip(entries, links[1:]):
        same = len(os.path.commonprefix([key, last]))
        content.append({"k": key[same:].encode(), "p": same, "t": link, "v": {"$link": cid_text(cid)}})
        last = key
    node = encode({"e": content, "l": links[0]})
    nodes.append(node)
    return {"$link": cid_text(cid_of(CBOR, node))}


def piece(content):
    """One of a CAR's, with its length before it."""
    length, before = len(content), b""
    while length > 127:
        before += bytes([length & 127 | 128])
        length >>= 7
    return before + bytes([length]) + content
