"""The program on one folder, through all its lives, and a disk that is slow for it."""

import asyncio
import base64
import os
import pathlib
import random
import secrets
import signal
import socket
import struct
import subprocess
import sys
import time

from wire import Client, NoAnswer

HERE = pathlib.Path(__file__).resolve().parent
# What the server says in every life.
USUAL = ["is served on", "THERE IS NO BACKUP", "by the size of the disk", "says who the client is", "connections at once", "diamondback: stopped"]


class Server:
    """The program on one folder, through all its lives."""

    def __init__(self, binary, folder, port, egress, sync_ms=0, more={}):  # noqa: B006
        self.binary, self.folder, self.port = binary, folder, port
        self.before, slow = slow_disk(binary, folder, sync_ms) if sync_ms else ([], {})
        self.log = folder / "server.log"
        self.read = 0
        self.process = None
        # Instead of the log's file, and what the child does before it becomes the server. ends.py wants these.
        self.errors = self.prepare = None
        password = secrets.token_hex(16)
        self.admin = "Basic " + base64.b64encode(f"admin:{password}".encode()).decode()
        settings = {
            "HOSTNAME": "pds.test", "DATA": folder / "data", "LISTEN": f"127.0.0.1:{port}", "EGRESS": f"127.0.0.1:{egress}", "PLC_URL": "https://plc.test",
            "ADMIN_PASSWORD": password, "SESSION_SECRET": secrets.token_hex(32), "ROTATION_KEY": f"{random.getrandbits(250) + 1:064x}",
            "INVITE_REQUIRED": "false", "RATE_LIMITS": "false", "LOOPS": 4, "MAIL_FROM": "pds@pds.test",
            "CLIENT_HEADER": "X-Forwarded-For",
        }  # fmt: skip
        # Older servers don't have this one, and refuse what they don't know. The directory is the one in wire.py.
        if b"PLC_WRITES" in pathlib.Path(binary).read_bytes():
            settings["PLC_WRITES"] = "true"
        self.environment = {f"DIAMONDBACK_{name}": str(value) for name, value in settings.items()} | slow | more
        # What a program has to say of itself to run with OAuth: an older one runs without, as it isn't whole there.
        self.oauth = None

    async def begin(self):
        environment = self.environment
        if self.oauth and self.oauth in pathlib.Path(self.binary).read_bytes():
            environment = environment | {"DIAMONDBACK_OAUTH": "true"}
        with open(self.log, "ab") as log:
            self.process = await asyncio.create_subprocess_exec(*self.before, self.binary, env=environment, stdout=log, stderr=self.errors or log, stdin=subprocess.DEVNULL, preexec_fn=self.prepare)

    async def start(self):
        """Seconds until it answers, or None if it ends instead."""
        began = time.monotonic()
        await self.begin()
        client = Client(self.port, "10.4.0.1")
        while self.process.returncode is None:
            try:
                if (await client.ask("GET", "/xrpc/_health")).status == 200:
                    took = time.monotonic() - began
                    client.close()
                    if not listens(self.process, self.port):
                        sys.exit(f"VOID: another program listens on port {self.port}, so this run says nothing")
                    return took
            except (OSError, NoAnswer):
                await asyncio.sleep(0.005)
        return None

    def signal(self, which):
        if self.process.returncode is None:
            self.process.send_signal(which)

    async def end(self):
        try:
            return await asyncio.wait_for(self.process.wait(), 20)
        except TimeoutError:
            self.signal(signal.SIGKILL)
            await self.process.wait()
            return "20 s without an end"

    def said(self):
        """What is new in its log, but for the usual."""
        with open(self.log, "rb") as log:
            log.seek(self.read)
            text = log.read()
        self.read += len(text)
        return [line for line in text.decode(errors="replace").splitlines() if not any(usual in line for usual in USUAL)]


# Sockets that have the ports of free_port, so that no other script on this machine takes one while its server is down between two of its lives.
HELD = []


def free_port():
    """One for the server, which listens again after every kill. The kernel's own choice won't do: it is from the range that every client on the
    machine gets its end of a connection from, so somebody may have it before the server does. The pairs of conformance/ use those from 28000 on."""
    first, last = 12_000, 27_999
    start = secrets.randbelow(last - first + 1)
    for step in range(last - first + 1):
        port = first + (start + step) % (last - first + 1)
        line = socket.socket()
        try:
            # Without SO_REUSEADDR it fails if another one has the port, whether that listens or only holds it. With it, from here on, our server can listen there.
            line.bind(("127.0.0.1", port))
            line.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            HELD.append(line)
            return port
        except OSError:
            line.close()
    raise OSError(f"no free port from {first} to {last}")


def points_to(link):
    """An open file may be closed at any moment, and a process may end."""
    try:
        return os.readlink(link)
    except OSError:
        return None


def listens(process, port):
    """Whether it is this process that listens on the port, or a child of it."""
    listeners = {f"socket:[{line.split()[9]}]" for line in pathlib.Path("/proc/net/tcp").read_text().splitlines() if f":{port:04X} 00000000:0000 0A " in line}
    pids = [process.pid]
    for pid in pids:
        try:
            files = list(pathlib.Path(f"/proc/{pid}/fd").iterdir())
            pids += map(int, pathlib.Path(f"/proc/{pid}/task/{pid}/children").read_text().split())
        except OSError:
            continue
        if listeners & {points_to(file) for file in files}:
            return True
    return False


def is_static(binary):
    """Whether no loader has to be named in it (PT_INTERP). Then LD_PRELOAD does nothing."""
    head = pathlib.Path(binary).read_bytes()[:4096]
    (at,), (size, count) = struct.unpack_from("<Q", head, 32), struct.unpack_from("<HH", head, 54)
    return all(struct.unpack_from("<I", head, at + i * size)[0] != 3 for i in range(count))


def slow_disk(binary, folder, sync_ms):
    """What to put before the program, and what to have in the environment, so that each sync takes up to so much longer."""
    if is_static(binary):
        # With -D the program is our child and strace isn't in between, so signals get where they should. Each sync takes the same time.
        delay = f"inject=fsync,fdatasync:delay_enter={int(sync_ms * 500)}"
        return ["strace", "-D", "-f", "-q", "--seccomp-bpf", "-e", "trace=fsync,fdatasync", "-e", delay, "-e", "signal=none", "-o", "/dev/null"], {}
    library = folder / "slow.so"
    subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", library, HERE / "slow.c", "-ldl"], check=True)
    return [], {"LD_PRELOAD": str(library), "SLOW_SYNC_US": str(int(sync_ms * 1000))}
