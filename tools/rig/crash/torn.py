"""The end of the store's log as a power cut may leave it: a further group behind the last whole one that isn't all there. A SIGKILL alone hardly ever makes
one, as the kernel still writes what it was given.

The group is made of batches that the log has already and gets the right sum, so nothing but its missing part speaks against it. Nobody was told of it.
So a start has to take the log as if it weren't there, and nothing of it may stay behind the end, where the next groups go."""

import dataclasses
import pathlib
import struct

PAGE = 4096
HEAD = 32
LARGEST = 33 << 20
PRIME = (1 << 61) - 1
GROUP, FILE, MARK = 0x3147_4244, 0x324C_4244, 0x314D_4244


def checksum(secret, data):
    state = 0
    for (word,) in struct.iter_unpack("<I", data):
        state = (state * secret + word) % PRIME
    return state


def encode(secret, position, batches):
    joined = b"".join(struct.pack("<I", len(batch)) + batch for batch in batches)
    head = struct.pack("<IIQQ", GROUP, len(batches), position, len(joined))
    joined += bytes(-(HEAD + len(joined)) % PAGE)
    return head + struct.pack("<Q", checksum(secret, head + joined)) + joined


class Log:
    """The newest file of the log in the folder of a server that isn't running."""

    def __init__(self, folder, path=None):
        self.path = path or max(folder.glob("*.log"))
        self.data = self.path.read_bytes()
        magic, _, self.secret, self.first = struct.unpack_from("<IIQQ", self.data)
        if magic != FILE:
            raise ValueError(f"{self.path.name} doesn't begin like a file of the log")
        # Where each group stands in the file, and the place behind the last one.
        self.groups, self.end = [], PAGE
        while size := self.size_at(self.end):
            self.groups.append(self.end)
            self.end += size
        # Only one group is ever written at a time, so no other one can be there in part.
        if self.groups and not self.is_whole(self.groups[-1]):
            self.end = self.groups.pop()
        self.was_stopped = self.reads_clean(folder / "mark")

    def size_at(self, at):
        if len(self.data) < at + PAGE:
            return 0
        magic, _, position, taken = struct.unpack_from("<IIQQ", self.data, at)
        size = -(-(HEAD + taken) // PAGE) * PAGE
        return size if magic == GROUP and position == self.first + at - PAGE and taken <= LARGEST and at + size <= len(self.data) else 0

    def is_whole(self, at):
        group = self.data[at : at + self.size_at(at)]
        return checksum(self.secret, group[:24] + group[HEAD:]) == struct.unpack_from("<Q", group, 24)[0]

    def batches(self, at):
        count, found = struct.unpack_from("<I", self.data, at + 4)[0], []
        at += HEAD
        for _ in range(count):
            size = struct.unpack_from("<I", self.data, at)[0]
            found.append(self.data[at + 4 : at + 4 + size])
            at += 4 + size
        return found

    def reads_clean(self, path):
        """Whether the store was closed at just this end. Then nothing was written since, and no torn group can be there."""
        marks = path.read_bytes() if path.exists() else b""
        found = (0, 0, 0)
        for at in (0, PAGE):
            if len(marks) >= at + 32 and marks[at : at + 4] == struct.pack("<I", MARK) and checksum(self.secret, marks[at : at + 24]) == struct.unpack_from("<Q", marks, at + 24)[0]:
                is_clean, counter, synced = struct.unpack_from("<IQQ", marks, at + 4)
                found = max(found, (counter, is_clean, synced))
        return found[1] == 1 and found[2] == self.first + self.end - PAGE


@dataclasses.dataclass
class Torn:
    """What was put behind the end."""

    kind: str
    name: str
    at: int  # in the file
    position: int  # in the log
    pages: int
    written: dict  # which of its bytes are there, by their places in the file

    def __str__(self):
        return f"{self.kind}, of {self.pages} pages at {self.at:#x} in {self.name}, position {self.position:#x}, {sum(map(len, self.written.values()))} bytes of it there"


def tear(folder, dice):
    """Puts a part of a further group behind the end, unless the store was stopped cleanly or its file is full. Gives it, or why there is none."""
    if not any(folder.glob("*.log")):
        return "no log yet"
    log = Log(folder)
    if log.was_stopped:
        return "stopped cleanly"
    if any(log.data[log.end :]):
        # No start has come far enough to write anything since.
        return "one is there already"
    room = (len(log.data) - log.end) // PAGE
    if not room:
        return "no room"
    # A file that was only just begun has none yet.
    donor = next((other for path in sorted(folder.glob("*.log"), reverse=True) if (other := Log(folder, path)).groups), None)
    if not donor:
        return "no batch to take"
    wanted = min(room, dice.choice([1, 1, 2, 3, 8, 40, dice.randrange(1, 300)])) * PAGE
    batches, taken = [], HEAD
    for _ in range(2000):
        for batch in donor.batches(dice.choice(donor.groups)):
            if taken + 4 + len(batch) <= wanted:
                batches.append(batch)
                taken += 4 + len(batch)
        if taken > wanted - PAGE // 2:
            break
    if not batches:
        return "no batch fits"
    position = log.first + log.end - PAGE
    group = encode(log.secret, position, batches)
    pages = {at: group[at : at + PAGE] for at in range(0, len(group), PAGE)}
    full = [at for at, page in pages.items() if any(page)]
    kinds = ["its head alone", "a part of its first page"] + ["its first pages", "all but one page", "any of its pages", "its pages in another order"] * (len(full) > 1)
    kind = dice.choice(kinds)
    if kind == "its head alone":
        written = {0: group[:HEAD]}
    elif kind == "a part of its first page":
        # Whole sectors, and fewer than hold everything.
        used = -(-len(pages[0].rstrip(b"\0")) // 512)
        written = {0: group[: 512 * dice.randrange(1, used)]} if used > 1 else {0: group[:HEAD]}
    elif kind == "its first pages":
        written = {at: pages[at] for at in full[: dice.randrange(1, len(full))]}
    elif kind == "all but one page":
        gone = dice.choice(full)
        written = {at: page for at, page in pages.items() if at != gone}
    elif kind == "any of its pages":
        written = {at: pages[at] for at in dice.sample(full, dice.randrange(1, len(full)))}
    else:
        others = full[:]
        while [pages[at] for at in others] == [pages[at] for at in full]:
            dice.shuffle(others)
        written = {at: pages[other] for at, other in zip(full, others)}
    written = {log.end + at: data for at, data in written.items()}
    with open(log.path, "r+b") as file:
        for at, data in written.items():
            file.seek(at)
            file.write(data)
    return Torn(kind, log.path.name, log.end, position, len(pages), written)


def left_of(folder, torn):
    """What is wrong with the log after a start, or None. Nobody may have asked that server for a write yet."""
    log = Log(folder)
    if log.path.name != torn.name:
        return None
    if log.end < torn.at:
        return f"the log's groups end at {log.end:#x} now"
    if any(log.data[log.end : torn.at + torn.pages * PAGE]):
        return f"something of it is still behind the last group, which ends at {log.end:#x}"
    return None


def stamp(folder):
    """The newest file of the log, and the one that a start writes it anew into, for `moment`."""
    newest = max(folder.glob("*.log"), default=None)
    beside = [folder / name for name in ("spare", "again")]
    return newest and newest.stat().st_ino, {path.name: path.stat().st_mtime_ns for path in beside if path.exists()}


def moment(folder, before):
    """How far a start came that was killed: `before` is what `stamp` gave before it."""
    (was, beside), (now, beside_now) = before, stamp(folder)
    if now != was:
        return "after the log's last file had been replaced"
    for name, at in beside_now.items():
        with open(pathlib.Path(folder) / name, "rb") as file:
            begins = file.read(4)
        if beside.get(name) != at and begins == struct.pack("<I", FILE):
            return "while the log's last file was written anew"
    return "before that"
