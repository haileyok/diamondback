#!/usr/bin/env python3
"""Damages a backup, one object after the other, and sees what a restore and `check-backup --all` say of it.

    tools/rig/build.py --real store build && tools/rig/crash/plants.py small
    tools/backup/rot.py --binary $RIG/../plants/small

A disk that keeps a backup for months can lose something, and an object that isn't what was written must never get into a data folder. But one bad blob mustn't cost anybody the rest either. The exit status is 0
if all went as expected.
"""

import argparse
import asyncio
import collections
import datetime
import pathlib
import random
import re
import shutil
import signal
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import kills  # noqa: E402

checks = [0, 0]


def check(is_right, what):
    checks[not is_right] += 1
    print(f"{'ok   ' if is_right else 'WRONG'} {what}", flush=True)


def spoil(path):
    """One bit is another one."""
    bytes_ = bytearray(path.read_bytes())
    bytes_[len(bytes_) // 2] ^= 4
    path.write_bytes(bytes_)


async def command(run, *words):
    environment = run.settings() | {"DIAMONDBACK_EGRESS": f"127.0.0.1:{run.egress}"} | {name: value for name, value in run.first.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET"))}
    process = await asyncio.create_subprocess_exec(run.args.binary, *words, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    said = (await process.communicate())[0].decode()
    return process.returncode, said


# How much longer an object is than what is in it (crates/backup/src/seal.rt).
MORE = 52


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, required=True)
    given = parser.parse_args()
    args = argparse.Namespace(
        binary=given.binary, seed="rot", rounds=0, seconds=20, accounts=12, pause=0.02, blobs=1e9, lost=5, store=None, keys="", egress=None, go_on=True, every=0, tool=None, records=0, both=False, pictures=0.12, keeps=False, longest=400
    )
    run = kills.Run(args)
    shutil.rmtree(run.folder, ignore_errors=True)
    (run.folder / "target").mkdir(parents=True)
    run.key, run.first = kills.secrets.token_hex(32), None
    run.egress, run.port = await kills.Outside(random.Random(1)).start(), kills.free_port()
    server = run.server("life-1")
    assert await server.start()
    run.dice = argparse.Namespace(choices=lambda *_: ["term"], random=random.random)
    await run.load(server, 20)
    # What was safe is what this spoils, and the names say no more how far one can come. What `kills.py` has to say of that is said here, if it matters.
    run.safe, run.reach, run.bad = [0, 0], lambda _: None, run.wrong.append
    good = run.folder / "good"
    target = run.folder / "target"
    target.rename(good)

    async def with_fault(name, act):
        """Does this to the backup, and gives what a restore and a check say. In between it is as it was."""
        shutil.rmtree(target, ignore_errors=True)
        shutil.copytree(good, target)
        act(target / name)
        code, checked = await command(run, "check-backup", "--all")
        shutil.rmtree(run.folder / "back", ignore_errors=True)
        point, said = await run.restored("back")
        said = said.replace("\n", " | ")
        return code, checked, point, said

    shutil.copytree(good, target)
    code, checked = await command(run, "check-backup", "--all")
    check(code == 0 and ", and 0 of them aren't" in checked, "a good backup is good")
    point, said = await run.restored("back")
    check(point and not point[1], "and can be restored")
    newest = point[0]
    lives = target / "log/00000001"
    pieces = sorted(path.name for path in lives.iterdir())

    # Somebody asks for a moment. Each piece says of when its last write is, and two that have the same time are from both sides of a file's end.
    names, ends, times = [], [], []
    for name in pieces:
        end, time_ms = (int(number, 16) for number in name.split("-")[1:3])
        if not times or time_ms > times[-1]:
            names, ends, times = [*names, name], [*ends, end], [*times, time_ms]
    middle = len(names) * 3 // 4

    async def asked(what, gone, time_ms, status, end):
        """Without these pieces, how it was at that time, by the command as an operator says it."""
        shutil.rmtree(target, ignore_errors=True)
        shutil.copytree(good, target)
        for name in gone:
            (lives / name).unlink()
        shutil.rmtree(run.folder / "back", ignore_errors=True)
        moment = datetime.datetime.fromtimestamp(time_ms // 1000, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.") + f"{time_ms % 1000:03}Z"
        code, said = await command(run, "restore", "--no-wait", "--before", moment, str(run.folder / "back"))
        last = said.strip().splitlines()[-1]
        is_told = "BUT NOT THE NEWEST" in last and "was wanted" in last
        # A picture that somebody took away again within a second or two never got there, and a moment from in between lacks it. That is said, and nobody has it any more.
        brief = set(re.findall(r"LACKS THE BLOB (\w+)", said))
        is_brief = bool(brief) and "THE POSTS ARE ALL THERE" in last and not brief & {path.name for path in (run.folder / "life-1/data/blobs").rglob("*")}
        check((code == status or status == 0 and code == 4 and is_brief) and is_told == (status == 4) and f"the state at {end} of life 1" in said, f"{what}: {code}, {last[:200]}")

    hole = names[middle : middle + 2]
    await asked("a moment whose piece is there", [], times[middle], 0, ends[middle])
    await asked("tomorrow, and nothing is missing", [], times[-1] + 86_400_000, 0, ends[-1])
    await asked("a moment inside of a hole", hole, times[middle + 1], 4, ends[middle - 1])
    await asked("a moment in front of a hole", hole, times[middle - 2], 0, ends[middle - 2])
    await asked("tomorrow, and the end of the log is gone", names[-3:], times[-1] + 86_400_000, 4, ends[-4])

    # By their names below things/ nobody can tell what they are, but by trying. Those that are as long as a file of an account here, and what the encryption adds, are most likely that.
    lengths = {path.stat().st_size + MORE for path in (run.folder / "life-1/data/store/accounts").rglob("*") if path.is_file()}
    things = sorted(str(path.relative_to(good)) for path in (good / "things").rglob("*") if path.is_file())
    random.Random(3).shuffle(things)
    files = [name for name in things if (good / name).stat().st_size in lengths]
    newest_things = sorted(things, key=lambda name: (good / name).stat().st_mtime)[-40:]
    kinds = collections.Counter()
    for name in [*things[:20], *newest_things, *files[:12]]:
        for act, word in ((spoil, "damaged"), (pathlib.Path.unlink, "gone")):
            code, checked, point, said = await with_fault(name, act)
            if point is None:
                check(False, f"{name} is {word}, and nothing can be restored: {said[-300:]}")
                continue
            moment, lacking = point
            if run.off:
                # One of its files. That account is off, and nobody else loses anything.
                kinds[f"file {word}"] += 1
                is_right = len(run.off) == 1 and not lacking and moment == newest and code == 1
            elif "that is of the server itself" in said:
                # Then an older moment is right for all.
                kinds[f"file of the server's own {word}"] += 1
                is_right = moment < newest and code == 1
            elif lacking:
                kinds[f"blob {word}"] += 1
                is_right = len(lacking) == 1 and moment == newest and code == 1
            else:
                # Nobody needs it any more.
                kinds[f"old thing {word}"] += 1
                is_right = moment == newest
            run.wrong.clear()
            await run.check("back", moment, lacking)
            # The store says of an account that is off what it lacks.
            is_right = is_right and all(run.off and what.startswith("the restored server says: store: ") for what in run.wrong)
            if not is_right:
                check(False, f"a thing is {word}: {code}, {newest - moment:.2f} s before the newest point, {len(lacking)} blobs are lacking, {len(run.off)} accounts are off, {run.wrong}")
    check(all(kinds[f"{kind} {word}"] for kind in ("blob", "file") for word in ("damaged", "gone")), f"what became of things: {dict(kinds)}")

    for name, what in ((pieces[-1], "the newest piece"), (pieces[-5], "one of the last pieces"), (pieces[len(pieces) // 2], "a piece from the middle")):
        for act, word in ((spoil, "damaged"), (pathlib.Path.unlink, "gone")):
            code, checked, point, said = await with_fault(f"log/00000001/{name}", act)
            run.wrong.clear()
            if point:
                await run.check("back", *point)
            check(point and not run.wrong and point[0] <= newest, f"{what} is {word}: {code}, and the point is {newest - point[0] if point else 0:.2f} s before the newest one")
    for path in sorted((good / "index/00000001").iterdir())[-1:]:
        for act, word in ((spoil, "damaged"), (pathlib.Path.unlink, "gone")):
            code, checked, point, said = await with_fault(path.relative_to(good), act)
            run.wrong.clear()
            if point:
                await run.check("back", *point)
            check(point and not run.wrong and point[0] == newest, f"the newest checkpoint is {word}, and an older one does it: {code}")
    for part in ("claims", "alive", "lists"):
        path = sorted(path for path in (good / part).rglob("*") if path.is_file())[-1]
        code, checked, point, said = await with_fault(path.relative_to(good), spoil)
        run.wrong.clear()
        if point:
            await run.check("back", *point)
        print(f"      {part} is damaged: check-backup ends with {code}, restore {'gets the newest point' if point and point[0] == newest else 'gets an older one' if point else 'says ' + said[-300:]}")
        # The claim is in the last sign too.
        check(not run.wrong and point and point[0] == newest, f"the last object of {part} is damaged: {run.wrong}")
    print(f"{checks[0]} went as expected, {checks[1]} didn't")
    sys.exit(1 if checks[1] else 0)


if __name__ == "__main__":
    asyncio.run(main())
