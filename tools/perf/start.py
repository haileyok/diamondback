#!/usr/bin/env python3
"""How long a server takes to start with what is in a folder, and what it has then.

    start.py PROGRAM FOLDER [--runs 5]

FOLDER is what conformance/slot makes for a server: data/diamondback and rotation.key. It works on copies of the data, in a box without a network, so nothing in FOLDER changes.
Each run starts the program, waits for its first answer, and ends it: once with a kill, so that the next start has to read the log, and once with SIGTERM, after which it needn't.
"""

import argparse
import http.client
import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time

PORT = 2583


def resident(pid):
    for line in pathlib.Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"):
            return int(line.split()[1]) / 1024


def start(program, folder):
    settings = {
        "HOSTNAME": "b.zz", "DID": "did:web:b.zz", "DATA": f"{folder}/data", "LISTEN": f"127.0.0.1:{PORT}", "EGRESS": "127.0.0.1:9", "PLC_URL": "https://plc.zz",
        "ROTATION_KEY_FILE": f"{folder}/rotation.key", "SESSION_SECRET": "conformance-session-secret-0123456789", "ADMIN_PASSWORD": "conf-admin", "LOOPS": "1",
    }  # fmt: skip
    begun = time.monotonic()
    server = subprocess.Popen([program], env={f"DIAMONDBACK_{name}": value for name, value in settings.items()}, stderr=subprocess.DEVNULL)
    while True:
        try:
            connection = http.client.HTTPConnection("127.0.0.1", PORT, timeout=60)
            connection.request("GET", "/xrpc/_health")
            assert connection.getresponse().status == 200
            break
        except ConnectionRefusedError:
            if server.poll() is not None:
                raise SystemExit("the server has ended")
            time.sleep(0.002)
    took = time.monotonic() - begun
    ticks = pathlib.Path(f"/proc/{server.pid}/stat").read_text().rsplit(")", 1)[1].split()
    return server, took, (int(ticks[11]) + int(ticks[12])) / os.sysconf("SC_CLK_TCK"), resident(server.pid)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("program")
    parser.add_argument("folder")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    options = parser.parse_args()
    if not options.inside:
        box = ["bwrap", "--dev-bind", "/", "/", "--unshare-net", "--unshare-pid", "--proc", "/proc", "--die-with-parent", sys.executable, *sys.argv, "--inside"]
        sys.exit(subprocess.run(box).returncode)
    source = pathlib.Path(options.folder)
    with tempfile.TemporaryDirectory(dir=source) as copy:
        subprocess.run(["cp", "-a", "--reflink=auto", source / "data/diamondback", f"{copy}/data"], check=True)
        shutil.copy(source / "rotation.key", copy)
        size = sum(path.stat().st_blocks * 512 for path in pathlib.Path(copy).rglob("*") if path.is_file())
        print(f"{size / 1e6:,.0f} MB on disk")
        for run in range(options.runs):
            for how in (signal.SIGKILL, signal.SIGTERM):
                server, took, cpu, memory = start(options.program, copy)
                print(f"run {run + 1}, after {'a stop' if how == signal.SIGKILL else 'a kill'}: {took * 1000:,.0f} ms to the first answer, {cpu:.2f} s of CPU, {memory:,.0f} MB resident", flush=True)
                server.send_signal(how)
                server.wait()


main()
