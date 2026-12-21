"""Where things are, for the Python tools of this repository. tools/paths.sh is the same for bash, and says which variables there are and what they are for.

A tool in a folder below this one finds it so, wherever it is started and also in a copy of the repository:

    sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
    import paths

RATTLE_REPO, REFERENCE and COCOON are put into the environment, for a tool that copies the repository into a folder and runs it there: what is beside the
original isn't beside the copy.
"""

import functools
import os
import pathlib
import shlex
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
RATTLE_REPO = pathlib.Path(os.environ.get("RATTLE_REPO") or ROOT.parent / "rattle")
REFERENCE = pathlib.Path(os.environ.get("REFERENCE") or ROOT.parent / "atproto")
COCOON = pathlib.Path(os.environ.get("COCOON") or ROOT.parent / "cocoon")
WORK = pathlib.Path(os.environ.get("DIAMONDBACK_WORK") or pathlib.Path.home() / ".cache/diamondback")
RATTLE_ENV = pathlib.Path(os.environ.get("RATTLE_ENV") or WORK / "toolchain/env.sh")
COMPILER = pathlib.Path(os.environ.get("COMPILER") or RATTLE_REPO / "rattle/build/rattle")
GENTLY = shlex.split(os.environ.get("GENTLY", ""))  # goes before each heavy command: [*GENTLY, "cargo", ..]
os.environ |= {"RATTLE_REPO": str(RATTLE_REPO), "REFERENCE": str(REFERENCE)}
os.environ.setdefault("COCOON", str(COCOON))  # empty means none, for a tool that can go without


@functools.cache
def _added():
    if not RATTLE_ENV.is_file():
        return {}
    said = subprocess.run(["bash", "-c", '. "$0" >&2 && exec env -0', RATTLE_ENV], stdout=subprocess.PIPE, check=True).stdout
    after = dict(each.split("=", 1) for each in os.fsdecode(said).split("\0") if each)
    # The checkout of Rattle is the one above, also if that file names another.
    return {name: value for name, value in after.items() if os.environ.get(name) != value and name not in ("_", "SHLVL", "PWD", "OLDPWD", "RATTLE_REPO")}


def toolchain():
    """The environment for cargo, rustc and bazel: this one, and what RATTLE_ENV adds to it."""
    return os.environ | _added()


def processors():
    """Which processors GENTLY leaves to a command, as in `taskset -c`. A container doesn't get them from who starts it."""
    return subprocess.run([*GENTLY, "sh", "-c", "taskset -cp $$"], stdout=subprocess.PIPE, text=True, check=True).stdout.split(": ")[-1].strip()
