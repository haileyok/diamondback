#!/usr/bin/env python3
"""Signs up many people at a whole server, started afresh again and again, whose directory is behind the real egress proxy: does the server ever lose the
directory's answer?

    CPUS=0-3 tools/net/attack/boxed.sh -e DIAMONDBACK_X=y POSTS SERVER tools/net/attack/signups.py tools/net/attack/twins.py -- ./posts ./signups.py ./SERVER STARTS EACH SEED

posts is posts/main.go, which has the proxy and the directory and gives the proxy's port as the first argument. EACH sign-ups come from four threads,
between lookups of handles that go out as well."""

import base64
import json
import os
import random
import shutil
import signal
import sys
import threading
import time

import twins


def one_start(number, server, egress, each, seed):
    if os.path.lexists("/box/fresh"):
        os.unlink("/box/fresh")
    os.symlink(os.path.abspath(server), "/box/fresh")
    twin = twins.Twin("fresh", 20000 + (seed * 1000 + number) % 10000, egress)
    admin = "Basic " + base64.b64encode(f"admin:{twins.ADMIN}".encode()).decode()
    code = twin.call("POST", "com.atproto.server.createInviteCode", {"useCount": each}, admin)["code"]
    left, made, wrong, lock = list(range(each)), [], [], threading.Lock()

    def sign_up(chance):
        while True:
            with lock:
                if not left:
                    return
                name = f"person{left.pop()}"
            for _ in range(chance.randrange(4)):
                try:
                    twin.call("GET", "com.atproto.identity.resolveHandle?handle=" + chance.choice(["nobody", "a", "inside"]) + ".example.com")
                except SystemExit:
                    pass  # some of them lead nowhere, and that is all the answer has to say
                except OSError as error:
                    with lock:
                        wrong.append(f"{name}'s question: {str(error)[-120:]}")
            time.sleep(chance.choice([0, 0, 0.0003, 0.02, 0.3]))
            try:
                twin.call("POST", "com.atproto.server.createAccount", {"handle": f"{name}.pds.test", "email": f"{name}@example.com", "password": "correct horse", "inviteCode": code})  # fmt: skip
                made.append(name)
            except (SystemExit, OSError, ValueError) as error:
                with lock:
                    wrong.append(f"{name}: {str(error)[-120:]}")

    threads = [threading.Thread(target=sign_up, args=(random.Random(seed * 100000 + number * 10 + i),)) for i in range(4)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    twin.process.send_signal(signal.SIGTERM)
    status = twin.process.wait(30)
    if len(made) + len(wrong) < each:
        wrong.append(f"only {len(made)} of {each} signed up")
    log = [line for line in open("/box/fresh.log", errors="replace").read().splitlines() if "no answer" in line]
    if wrong or log or status != 0:
        print(f"WRONG: start {number}: status {status}", *wrong, *log, sep="\n  ", flush=True)
    os.unlink("/box/fresh.log")
    shutil.rmtree("/box/fresh-data")
    for key in ("ADMIN_PASSWORD", "SESSION_SECRET", "ROTATION_KEY"):
        os.unlink(f"/box/fresh-{key}")
    return bool(wrong or log or status != 0)


def main():
    egress, server, starts, each, seed = int(sys.argv[1]), sys.argv[2], *map(int, sys.argv[3:6])
    twins.PLC = "https://plc.example.com"
    began = time.time()
    failed = sum(one_start(number, server, egress, each, seed) for number in range(starts))
    print(f"{starts} starts with {each} sign-ups each in {time.time() - began:.0f} s, {failed} wrong")
    sys.exit(failed > 0)


main()
