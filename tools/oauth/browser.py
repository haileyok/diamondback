#!/usr/bin/env python3
"""What a real browser makes of our sign-in page, with the real program and the real store: whether it shows it as it is meant, sends the form as we need
it, and keeps other sites out as OAUTH.md says.

    tools/rig/build.py --real store build
    tools/oauth/browser.py [--binary PATH] [--modules NODE_MODULES] [--browser PATH]

The browser is Chromium without a window, as Playwright installs it. All of it runs in a box that has a network of its own with nobody else in it, and
may write to its scratch folder only, where page.png shows the page after a wrong password, and list.png the list of apps. The exit status is 1 if something was wrong.
"""

import argparse
import asyncio
import json
import os
import pathlib
import signal
import subprocess
import sys

from library import IN_BOX, MODULES, RIG, ROOT, SCRATCH, USUAL, Apps, enter_box, tell
from server import Server, free_port

APP, LOCAL = "https://app.example.com/callback", "http://127.0.0.1:8080/callback"
LIST = [["Apps that can use alice.pds.test"] + ["app.example.com", "End its access"] * 2, True, " ".join(["false"] * 8), " ".join(["true"] * 4 + ["false"] * 4), 200]
LIST_LESS = [["Apps that can use alice.pds.test", "That app has no access any more.", "app.example.com", "End its access"], False, "invalid_grant", 200]
LIST_AFTER = [["Apps that can use alice.pds.test", "That app has no access any more."], "https://pds.test/account/end", 401]
DENIED = ["iss", "state", "error", "error_description"]


def browsers():
    return sorted((pathlib.Path.home() / ".cache/ms-playwright").glob("chromium_headless_shell-*/*/chrome-headless-shell"))


async def saw(modules, port, browser):
    """What browser.mjs says."""
    command = ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=pds.test", "-keyout", SCRATCH / "key.pem", "-out", SCRATCH / "cert.pem"]
    subprocess.run(command, check=True, capture_output=True)
    node = await asyncio.create_subprocess_exec("node", ROOT / "tools/oauth/browser.mjs", modules, str(port), browser, SCRATCH, stdout=asyncio.subprocess.PIPE)
    text, _ = await asyncio.wait_for(node.communicate(), 120)
    if node.returncode:
        sys.exit(f"browser.mjs ended with {node.returncode}")
    return json.loads(text)


async def main(binary, modules, browser):
    server = Server(binary, SCRATCH, free_port(), await Apps().start(), more={"DIAMONDBACK_OAUTH": "true"})
    if await server.start() is None:
        sys.exit(f"the server doesn't start: see {server.log}")
    try:
        found = await saw(modules, server.port, browser)
    finally:
        server.signal(signal.SIGTERM)
        await server.end()

    ours = {"origin": "https://pds.test", "sec-fetch-site": "same-origin", "sec-fetch-dest": "document"}
    arrives = lambda place, names: [{"place": place, "names": names, "referer": None}]  # noqa: E731
    checks = [
        ("the page: what it says, and that its style counts", found["page"], ["Let app.example.com use your account at pds.test?", "480px"]),
        ("what the browser fetched for it", found["fetched"], ["GET /oauth/authorize"]),
        ("a script that somebody got into it", found["script"], "didn't run"),
        ("a wrong password: what the form says, and what is still in it", found["wrong"], ["Invalid identifier or password", "alice.pds.test", ""]),
        ("what the browser sent with the form", found["sent"], ours),
        ("allowed: what the app gets", found["allowed"], arrives(APP, ["iss", "state", "code"])),
        ("allowed by the enter key", found["entered"], arrives(APP, ["iss", "state", "code"])),
        ("the list of apps: what it says to whoever comes, and how many forms it has", found["asksWho"], ["Apps that can use your account at pds.test", 1]),
        ("the list: what is in it, what is hidden in it before and after a click, and what the app hears", found["list"], LIST),
        ("the list without the first, for which the app hasn't come yet, and what it hears when it comes now", found["listLess"], LIST_LESS),
        ("the list, once the app's access was ended", found["listAfter"], LIST_AFTER),
        ("what the browser fetched for the list", found["listFetched"], ["GET /account", "POST /account", "POST /account/end", "POST /account/end"]),
        ("the list in a frame of another site, and in a window that it has opened", found["listHeld"], ["chrome-error://chromewebdata/", "closed"]),
        ("a form of another site with somebody's password, to see the list", found["listForeign"], {"origin": "https://evil.example.com", "says": "This can't go on", "arrived": []}),
        ("denied without a password", found["denied"], arrives(APP, DENIED)),
        ("denied, to a program on the same machine", found["local"], arrives(LOCAL, DENIED)),
        ("in a frame of another site, and in a window that it has opened, of which it loses its hold", found["held"], ["chrome-error://chromewebdata/", "closed"]),
        ("the same without our headers. The frame has a page of ours then, but that is a refusal, by Sec-Fetch-Dest", found["bare"], ["https://pds.test/oauth/authorize", "open"]),
        ("a form of another site, to deny", found["foreign"], {"origin": "https://evil.example.com", "says": "This can't go on", "arrived": []}),
        ("the same, from a page that hides where it is", found["hidden"], {"origin": "null", "says": "This can't go on", "arrived": []}),
        ("the same with somebody's password, to allow", found["login"], {"origin": "https://evil.example.com", "says": "This can't go on", "arrived": []}),
        # With `no-referrer`, which one would rather have, the browser hides from us that the form is ours. If this gets through, OAUTH.md is wrong.
        ("our own form, if the page asked for no referrer at all", found["planted"], {"origin": "null", "says": "This can't go on", "arrived": []}),
        ("what the browser complained of", found["complaints"], []),
        ("what is in the server's log", [line for line in server.said() if not any(usual in line for usual in USUAL)], []),
    ]
    return tell(checks)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--modules", type=pathlib.Path, default=MODULES)
    parser.add_argument("--browser", type=pathlib.Path, default=(browsers() or [None])[-1])
    options = parser.parse_args()
    if options.browser is None:
        sys.exit("there is no Chromium in ~/.cache/ms-playwright")
    if IN_BOX not in os.environ:
        sys.exit(enter_box())
    sys.exit(asyncio.run(main(options.binary, options.modules.resolve(), options.browser)))
