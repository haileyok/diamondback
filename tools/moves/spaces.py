#!/usr/bin/env python3
"""Two servers have a space together, and one of them is the reference. Then the space moves from the one to the other and back.

    REFERENCE=CHECKOUT tools/moves/spaces.py PROGRAM [--folder PATH]

REFERENCE is a built checkout, as for tools/reference-tests, and is only read. PROGRAM is any build of ours. They run as real processes in the network of tools/moves/run.py, without a relay:
loopback and nothing else, with names, TLS and mail, and the PLC directory's own server. Once the space's authority has an account at ours and once at the reference, and there are writers at
both. Somebody keeps a copy of the space all the while with the reference's own library (@atproto/lex-space), which checks each MAC and each hash. spaces.mjs has the scenes. After each of them that
copy, the authority's list of writers and what each writer's own server says to them have to be the same. The exit status is 1 if something wasn't as it should be, or if there were more or
fewer checks than CHECKS, so a scene that is left out can't pass. It takes three minutes, most of which is waiting: a server that was away is told again after 30 to 60 seconds.
"""

import argparse
import json
import os
import pathlib
import signal
import subprocess
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import network as net  # noqa: E402
from network import DOMAIN, HERE, Server, paths  # noqa: E402

CHECKS = 463
COPIES = 2590


def build(work):
    env = os.environ | {"CGO_ENABLED": "0"}
    for name, folder, package in (("internet", HERE / "internet", "."), ("egress", paths.ROOT / "conformance", "./egress")):
        subprocess.run([*paths.GENTLY, "go", "build", "-p", "4", "-trimpath", "-o", work / name, package], cwd=folder, env=env, check=True)


def main():
    parser = argparse.ArgumentParser(usage=__doc__)
    parser.add_argument("binary", type=pathlib.Path)
    parser.add_argument("--folder", type=pathlib.Path, default=paths.WORK / "moves-spaces")
    args = parser.parse_args()
    if not (paths.REFERENCE / "packages/lex/lex-space/dist/index.js").exists():
        sys.exit(f"{paths.REFERENCE} (REFERENCE) isn't a checkout of the reference that is built and has spaces: see tools/reference-tests/README.md")
    folder, work = args.folder.resolve() / "run", args.folder.resolve() / "programs"
    if net.IN_BOX not in os.environ:
        work.mkdir(parents=True, exist_ok=True)
        build(work)
        sys.exit(net.enter_box(folder))
    network = net.Network(folder, work)
    # Whoever follows the network stands in for the relay too, which has nothing to do with spaces.
    network.set_places({f"plc.{DOMAIN}": net.DIRECTORY, f"copies.{DOMAIN}": COPIES} | {f"{name}.{DOMAIN}": net.FOLLOWER for name in ("view", "mod", "relay")})
    network.run("others", ["node", HERE / "others.mjs", paths.REFERENCE.resolve(), DOMAIN], network.trusts)
    network.wait(lambda: network.site("plc").ask("GET", "/_health").status == 200, "the directory")
    servers = {"ours": Server(network, "ours", "ours", args.binary.resolve(), more={"SPACES": "true"}), "theirs": Server(network, "theirs", "theirs")}
    # The scenes ask for what only this program can do: a line of JSON each, and a line back.
    does = {
        "kill": lambda name: network.end(name, signal.SIGKILL),
        "start": lambda name: servers[name].again() if name in network.programs else start(network, servers[name]),
        "last mail": lambda: network.last_mail(),
        "code": lambda address, before: network.code(address, "PLC", before),
    }
    env = {key: value for key, value in os.environ.items() if not key.startswith("DIAMONDBACK_")} | network.trusts
    with open(folder / "scenes.log", "w") as log:
        scenes = subprocess.Popen(["node", HERE / "spaces.mjs", paths.REFERENCE.resolve(), DOMAIN, str(COPIES)], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True)
        checks = wrong = None
        for line in scenes.stdout:
            said = json.loads(line)
            if "do" in said:
                scenes.stdin.write(json.dumps({"is": does[said["do"]](*said["with"])}) + "\n")
                scenes.stdin.flush()
            elif "scene" in said:
                print(f"{'WRONG' if said['wrong'] else 'ok   '}  {said['scene']} ({said['checks']} checks, {said['seconds']:.1f} s)", *(f"         {one}" for one in said["wrong"]), sep="\n", flush=True)
            else:
                checks, wrong = said["checks"], said["wrong"]
        scenes.wait()
    if checks is None:
        sys.exit(f"spaces.mjs has ended: {(folder / 'scenes.log').read_text()[-2000:]}")
    print(f"{checks} checks of {CHECKS}, {wrong} wrong. The logs are in {folder}")
    sys.exit(0 if scenes.returncode == 0 and wrong == 0 and checks == CHECKS else 1)


def start(network, server):
    if server.kind == "ours":
        network.end(f"{server.name}-egress")
    server.start()


if __name__ == "__main__":
    main()
