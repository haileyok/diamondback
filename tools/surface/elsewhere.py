#!/usr/bin/env python3
"""Whether a DID document can lead a request that is passed on into our own network, tried on a server with the real egress proxy.

    CONF_NAME=... CONF_PORT=... tools/surface/elsewhere.py

Needs a pair that conformance/run.sh has started, and asks its server B. The names below .private, .loopback and so on are the harness's own: its DNS server
gives them addresses that nobody may be led to. Nothing listens on the container's 127.0.0.1:443, so that a request which got there would look like one that was
refused. So this puts a listener there, sees that it hears a connection to such a name, and then that it hears none from us.

After that it sends bodies that are too long or too slow for what they are, since only the real http crate shows that the client hears of it.
"""

import base64
import json
import os
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request

CONTAINER = "cocoon-conf-" + os.environ["CONF_NAME"]
PORT = int(os.environ["CONF_PORT"])
SERVER, CONTROL = f"http://127.0.0.1:{PORT + 1}", f"http://127.0.0.1:{PORT + 3}"
RUN = f"{time.time_ns() // 1000 % 10**10:010}"
LIKES = "app.bsky.feed.getLikes"


# Runs its argument with the node that runs the reference.
NODE = 'for p in /proc/[0-9]*; do case $(readlink $p/exe) in */node) exec $p/exe -e "$1";; esac; done'
# Says "hit" for each connection, and ends with its input.
LISTEN = """
require("net").createServer(s => { console.log("hit"); s.destroy(); }).listen(443, "127.0.0.1", () => console.log("ready"));
process.stdin.on("end", () => process.exit()).resume();
"""


class Listener:
    def __init__(self):
        command = ["docker", "exec", "-i", CONTAINER, "sh", "-c", NODE, "sh", LISTEN]
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        assert self.process.stdout.readline() == "ready\n"

    def close(self):
        """How many connections there were."""
        self.process.stdin.close()
        return self.process.stdout.read().count("hit")


def connect(host):
    code = f'require("net").connect(443, "{host}").on("connect", function () {{ this.end(); }}).on("error", e => {{ console.log(e); process.exit(1); }})'
    subprocess.run(["docker", "exec", CONTAINER, "sh", "-c", NODE, "sh", code], check=True)


def call(base, path, body=None, headers=None):
    data = None if body is None else json.dumps(body).encode()
    named = {"Host": "b.zz", "X-Forwarded-For": "192.0.2.77", "X-Forwarded-Proto": "https"} if base == SERVER else {}
    request = urllib.request.Request(base + path, data, named | ({"Content-Type": "application/json"} if data else {}) | (headers or {}))
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return answer.status, answer.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()


def respond(host, path, body, status=200, headers=None):
    text = base64.b64encode(json.dumps(body).encode()).decode()
    answer = {"host": host, "path": path, "status": status, "body": text, "headers": {"Content-Type": ["application/json"]} | (headers or {})}
    assert call(CONTROL, "/respond", answer)[0] == 200


def captured():
    status, text = call(CONTROL, "/captures?drain=1")
    assert status == 200
    return json.loads(text) or []


def claims(capture):
    token = capture["headers"]["Authorization"][0].removeprefix("Bearer ")
    part = token.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))


def send(headers, pieces):
    """The answer to a request with these pieces of a body, and after how long it came."""
    began = time.monotonic()
    with socket.create_connection(("127.0.0.1", PORT + 1), timeout=30) as client:
        client.sendall("".join(f"{line}\r\n" for line in headers).encode() + b"\r\n")
        try:
            for piece in pieces:
                client.sendall(piece)
        except OSError:
            pass  # It doesn't want more, but it has answered.
        answer = b""
        while b"\r\n\r\n" not in answer or answer.endswith(b"\r\n\r\n"):
            more = client.recv(65536)
            if not more:
                break
            answer += more
    return answer.partition(b"\r\n")[0].decode(), answer.rpartition(b"\r\n")[2].decode(), time.monotonic() - began


def main():
    status, text = call(SERVER, "/xrpc/com.atproto.server.createAccount", {"handle": f"else{RUN}.b.zz", "email": f"else{RUN}@b.zz", "password": "password-else"})
    assert status == 200, text
    account = json.loads(text)
    session = {"Authorization": "Bearer " + account["accessJwt"], "Cookie": "a=b"}

    host = f"guide-{RUN}.zz"
    did = f"did:web:{host}"
    good = f"good-{RUN}.zz"
    hidden = f"hidden-{RUN}.private.zz"
    walls = {
        "private": f"https://in-{RUN}.private.zz", "loopback": f"https://in-{RUN}.loopback.zz", "nobody": f"https://in-{RUN}.nx.zz",
        "silent": f"https://in-{RUN}.refused.zz", "forged": f"https://in-{RUN}.badtls.zz", "address": "https://127.0.0.1", "number": "https://2130706433",
        "six": "https://[::1]", "plain": f"http://{good}", "path": f"https://{good}/admin?", "user": f"https://{good}@in-{RUN}.loopback.zz", "bare": "https://egress",
    }
    services = [{"id": f"#{name}", "type": "X", "serviceEndpoint": url} for name, url in ({"good": f"https://{good}"} | walls).items()]
    respond(host, "/.well-known/did.json", {"@context": ["https://www.w3.org/ns/did/v1"], "id": did, "service": services})
    respond(good, "/xrpc/" + LIKES, {"likes": []})
    respond(good, "/xrpc/app.bsky.feed.getQuotes", {}, 302, {"Location": [f"https://in-{RUN}.loopback.zz/x"]})
    captured()

    problems = []
    listener = Listener()
    connect(f"control-{RUN}.loopback.zz")

    def check(name, is_right, found):
        print("ok  " if is_right else "FAIL", name, found)
        if not is_right:
            problems.append(name)

    def ask(to, method=LIKES):
        status, text = call(SERVER, f"/xrpc/{method}?uri=x", None, session | {"Atproto-Proxy": to})
        there = [capture for capture in captured() if capture["path"].startswith("/xrpc/") or capture["host"] != host]
        return status, text.decode(errors="replace"), there

    status, text, there = ask(f"{did}#good")
    is_right = status == 200 and len(there) == 1 and there[0]["host"] == good and "Cookie" not in there[0]["headers"]
    told = claims(there[0]) if is_right else {}
    is_right = is_right and (told["iss"], told["aud"], told["lxm"]) == (account["did"], did, LIKES)
    check("a service with a name of its own", is_right, (status, told))
    answers = set()
    for name, url in walls.items():
        status, text, there = ask(f"{did}#{name}")
        answers.add((status, text))
        check(url, status == 502 and there == [], (status, text, [capture["host"] for capture in there]))
    check("nobody can tell them apart", len(answers) == 1, answers)
    status, text, there = ask(f"{did}#good", "app.bsky.feed.getQuotes")
    check("a redirect isn't followed", status == 302 and [capture["host"] for capture in there] == [good], (status, text))
    for other in (f"did:web:{hidden}", *(f"did:web:in-{RUN}.{part}.zz" for part in ("loopback", "nx", "refused", "badtls"))):
        respond(other.removeprefix("did:web:"), "/.well-known/did.json", {"id": other, "service": [{"id": "#x", "type": "X", "serviceEndpoint": f"https://{good}"}]})
        status, text, there = ask(f"{other}#x")
        is_right = status == 400 and json.loads(text)["message"] == "could not resolve proxy did" and there == []
        check(f"the document of {other}", is_right, (status, text))
    hits = listener.close()
    check("only the control got to 127.0.0.1", hits == 1, hits)

    mute, most = "/xrpc/app.bsky.graph.muteActor", 10 << 20
    respond(good, mute, 1)
    head = [f"POST {mute} HTTP/1.1", "Host: b.zz", "X-Forwarded-For: 192.0.2.77", f"Authorization: Bearer {account['accessJwt']}", "Content-Type: x/y", f"Atproto-Proxy: {did}#good"]
    chunk = b"10000\r\n" + bytes(1 << 16) + b"\r\n"
    too_long = ("HTTP/1.1 413 Payload Too Large", '{"error":"PayloadTooLarge","message":"request entity too large"}')

    def told(name, headers, pieces, answer, soonest=0, latest=8):
        first, last, time = send(head + headers, pieces)
        there = [capture for capture in captured() if capture["path"] == mute]
        check(name, (first, last) == answer and soonest <= time < latest, (first, last, round(time, 1), len(there)))
        return there

    there = told("a body as long as may be", [f"Content-Length: {most}"], [bytes(most)], ("HTTP/1.1 200 OK", "1"))
    check("it is there once", len(there) == 1, len(there))
    there = told("the same in chunks", ["Transfer-Encoding: chunked"], [chunk] * 160 + [b"0\r\n\r\n"], ("HTTP/1.1 200 OK", "1"))
    check("it is there once", len(there) == 1, len(there))
    there = told("a body that says that it is longer", [f"Content-Length: {most + 1}"], [], too_long, latest=1)
    check("nobody was asked", there == [], len(there))
    # What the other server saw of these two isn't checked here: the harness doesn't say of a body that it broke off.
    told("one that doesn't say so", ["Transfer-Encoding: chunked"], [chunk] * 160 + [b"1\r\nx\r\n"], too_long)
    told("a body that doesn't come", ["Content-Length: 100000"], [bytes(1000)], ("HTTP/1.1 408 Request Timeout", '{"error":"RequestTimeout","message":"The body came too slowly"}'), 10, 11)
    if problems:
        sys.exit(f"{len(problems)} of the checks failed")


main()
