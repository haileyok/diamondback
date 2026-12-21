"""Whatever opens thousands of connections does so on a loopback of its own, see alone.rs."""

import os
import sys


def go_alone():
    """Moves this program there, unless it is there, by starting it once more."""
    with open("/proc/self/net/dev") as interfaces:
        if all(line.lstrip().startswith("lo:") for line in interfaces.readlines()[2:]):
            return
    try:
        os.execvp("bwrap", ["bwrap", "--dev-bind", "/", "/", "--unshare-net", "--unshare-pid", "--proc", "/proc", "--die-with-parent", sys.executable, *sys.argv])
    except OSError as error:
        sys.exit(f"this opens thousands of connections and runs only on a loopback of its own, but bwrap doesn't start: {error}")
