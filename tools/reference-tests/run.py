#!/usr/bin/env python3
"""Runs the reference PDS's own tests (packages/pds/tests) against diamondback, and says how many of those that can be asked of a server pass.

    REFERENCE=CHECKOUT tools/reference-tests/run.py BINARY [--only FILE..] [--control] [--workers N] [--out FOLDER] [--keep]

README.md says how to make CHECKOUT, which is only read. What the servers have written goes when they stop, and their logs if every test ended as expected, both not with --keep. --control runs the same tests against the reference itself. With --only the files are named as in packages/pds/tests, and a part
of a name will do. All of it runs in a network with loopback and nothing else, together with a Postgres and a Redis in containers, for the AppView. The exit status is 1 if a test fails
that verdicts.txt doesn't have, and 2 if one that it has passes by now.
"""

import argparse
import collections
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import paths  # noqa: E402

KINDS = {"passed": "pass", "purpose": "differ on purpose", "todo": "ought to pass", "inside": "look inside", "none": "about what we don't have", "FAILED": "FAIL"}


def docker(*args, check=True):
    return subprocess.run(["docker", *args], stdout=subprocess.PIPE, text=True, check=check).stdout.strip()


class Network:
    """A network with a Postgres and a Redis in it, and nobody else."""

    def __init__(self):
        self.names = [f"reference-tests-{os.getpid()}-{one}" for one in ("postgres", "redis")]

    def __enter__(self):
        # The images that the reference's own tests take (packages/dev-infra).
        options = ["-c", "max_connections=1000", "-c", "fsync=off", "-c", "synchronous_commit=off", "-c", "full_page_writes=off"]
        docker("run", "--detach", "--rm", "--name", self.names[0], "--network", "none", "--tmpfs", "/var/lib/postgresql/data", "--env", "POSTGRES_USER=pg", "--env", "POSTGRES_PASSWORD=password", "postgres:14.4-alpine", *options)
        docker("run", "--detach", "--rm", "--name", self.names[1], "--network", f"container:{self.names[0]}", "redis:7.0-alpine")
        for _ in range(200):
            if subprocess.run(["docker", "exec", self.names[0], "pg_isready", "-q", "-h", "127.0.0.1", "-U", "pg"]).returncode == 0:
                break
            time.sleep(0.1)
        self.inside = ["nsenter", "--preserve-credentials", "-U", "-n", "-t", docker("inspect", "-f", "{{.State.Pid}}", self.names[0])]
        return self

    def __exit__(self, *_):
        docker("rm", "--force", *self.names, check=False)


def verdicts():
    lines = [line for line in (HERE / "verdicts.txt").read_text().splitlines() if line and not line.startswith("#")]
    return [[part.strip() for part in line.split(" | ", 3)] for line in lines]


def verdict_of(known, file, name):
    """Of a file's name the beginning is enough, if it is written without its end."""
    for kind, start, title, why in known:
        if (file == start or not start.endswith(".ts") and file.startswith(start)) and (title == "*" or name.startswith(title)):
            return kind, why, title
    return None


def main():
    parser = argparse.ArgumentParser(usage=__doc__)
    parser.add_argument("binary", type=pathlib.Path)
    parser.add_argument("--only", nargs="*", default=[])
    parser.add_argument("--control", action="store_true")
    parser.add_argument("--workers", type=int, default=6)
    parser.add_argument("--out", type=pathlib.Path, default=paths.WORK / "reference-tests")
    parser.add_argument("--keep", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve()
    shutil.rmtree(out / "servers", ignore_errors=True)
    out.mkdir(parents=True, exist_ok=True)
    pds = paths.REFERENCE.resolve() / "packages/pds"
    vitest = pds / "node_modules/vitest/vitest.mjs"
    if not (paths.REFERENCE / "packages/dev-env/dist/index.js").exists() or not vitest.exists():
        sys.exit(f"{paths.REFERENCE} isn't a checkout of the reference whose dev-env is built: see README.md")
    env = {name: value for name, value in os.environ.items() if not name.startswith("DIAMONDBACK_")}
    env |= {"REFERENCE_TESTS": str(paths.REFERENCE.resolve()), "DIAMONDBACK_BINARY": str(args.binary.resolve()), "DIAMONDBACK_TRIES": str(out / "servers"), "DEV_INFRA": "off"} | ({"DIAMONDBACK_KEEP": "1"} if args.keep else {})
    env |= {"DB_POSTGRES_URL": "postgresql://pg:password@127.0.0.1:5432/postgres", "REDIS_HOST": "127.0.0.1:6379"}
    chosen = ["--project", "integration"] if args.control else ["--config", HERE / "vitest.config.mjs"]
    report, log = out / "report.json", out / "log"
    report.unlink(missing_ok=True)
    with Network() as network, open(log, "w") as said:
        command = [*paths.GENTLY, *network.inside, "node", vitest, "run", *chosen, "--maxWorkers", str(args.workers), "--reporter=json", "--reporter=default", f"--outputFile.json={report}"]
        subprocess.run([*command, *(f"tests/{one}" for one in args.only)], cwd=pds, env=env, stdout=said, stderr=subprocess.STDOUT)
    if not report.exists():
        sys.exit(f"the tests didn't run: see {log}")
    status = tell(json.loads(report.read_text()), args.control)
    if not status and not args.keep:
        shutil.rmtree(out / "servers", ignore_errors=True)
    sys.exit(status)


def tell(report, is_control):
    known, all_, stale, unknown = verdicts(), collections.Counter(), [], []
    for file in sorted(report["testResults"], key=lambda one: one["name"]):
        name = file["name"].partition("/packages/pds/tests/")[2]
        counts = collections.Counter()
        tests = file["assertionResults"] or [{"fullName": "", "title": "", "status": "failed", "failureMessages": [file["message"]]}]
        for test in tests:
            if test["status"] not in ("passed", "failed"):
                continue
            verdict = None if is_control else verdict_of(known, name, test["title"])
            if test["status"] == "passed":
                counts["passed"] += 1
                # What needs nothing of a server passes also in a file that is about something else.
                if verdict and (verdict[0] in ("todo", "purpose") or verdict[2] != "*"):
                    stale.append(f"{name}: {test['title']}")
            else:
                counts[verdict[0] if verdict else "FAILED"] += 1
                if not verdict:
                    message = re.sub(r"\x1b\[[0-9;]*m", "", "\n".join(test["failureMessages"]))
                    unknown.append(f"{name}: {test['title']}\n         {message.partition(chr(10) + '    at ')[0][:400]}")
        all_ += counts
        print(f"{name:55}" + ", ".join(f"{count} {KINDS[kind]}" for kind, count in counts.items()))
    print(*(f"FAILS  {one}" for one in unknown), *(f"PASSES BY NOW, take it out of verdicts.txt: {one}" for one in stale), sep="\n")
    asked = all_.total() - all_["inside"] - all_["none"]
    for kind, words in KINDS.items():
        print(f"{all_[kind]:6} {words}")
    print(f"{all_['passed']} of {asked} that can be asked of a server pass, of {all_.total()} in all")
    return 1 if unknown else 2 if stale else 0


if __name__ == "__main__":
    main()
