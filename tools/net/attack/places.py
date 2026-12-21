#!/usr/bin/env python3
"""Do unfinished requests keep everybody else out? Many addresses have as many requests as they may, each with one byte of its body sent, through deploy's stand-in for
cloudflared and its relay to a server on loopback, and honest visitors come meanwhile.

    tools/net/attack/places.py SERVER [-n 6000] [-p 5000] [-m 6250] [-s 30] [--again SECONDS] [--path /echo] [--loops 2]

SERVER is a program from tools/net/tests/serve.rs. -n is how many unfinished requests there are, -p the server's places, -m how many connections the relay takes, -s for how long.
With --again each of them is given up after so many seconds for a new one, and whoever is ended opens a new one at once: the stand-in doesn't tell its visitor that the server
has ended a request before all of its body is there. It fails if an honest request got no 200, or took longer than 5 s.
A 502 is the relay's or the stand-in's, and doesn't count if their log says that they turned somebody away: at some thousand new connections a second their own queues are full.
What this shows only holds for a proxy that passes a request on before its body is whole. Cloudflare doesn't (measured)."""
import argparse, collections, http.client, os, pathlib, re, resource, selectors, shutil, socket, subprocess, sys, tempfile, threading, time

import alone

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
import paths  # noqa: E402

root = paths.ROOT
pin = paths.GENTLY


def build(folder, most):
    """The relay, with this limit, and the stand-in."""
    shutil.copytree(root / "deploy", folder / "deploy")
    main = folder / "deploy/relay/main.go"
    text = main.read_text()
    takes = '"most"' in text
    if not takes:
        text, count = re.subn(r"(\bmost\s+= )\d+", rf"\g<1>{most}", text)
        assert count == 1, "the relay's limit isn't where it was"
        main.write_text(text)
    for name in ("relay", "tools"):
        subprocess.run([*pin, "go", "build", "-o", folder / name, f"./{name}"], cwd=folder / "deploy", check=True, env=os.environ | {"GOPROXY": "off", "GOFLAGS": "-mod=mod"})
    return ["-most", str(most)] if takes else []


def free_port():
    with socket.create_server(("127.0.0.1", 0)) as it:
        return it.getsockname()[1]


class Attack(threading.Thread):
    def __init__(self, port, count, path, again):
        super().__init__(daemon=True)
        self.port, self.count, self.path, self.again = port, count, path, again
        self.goes, self.opened, self.ended, self.open = True, 0, collections.Counter(), 0

    def run(self):
        waits, free, queue = selectors.DefaultSelector(), list(range(self.count)), collections.deque()

        def give_up(stream, index, why):
            self.ended[why] += 1
            waits.unregister(stream)
            stream.close()
            self.open -= 1
            if self.again:
                free.append(index)

        while self.goes:
            while self.again and queue and queue[0][0] < time.monotonic() - self.again:
                _, stream, index = queue.popleft()
                if stream.fileno() >= 0:
                    give_up(stream, index, "given up")
            for index in free[:200]:
                stream = socket.create_connection(("127.0.0.1", self.port), timeout=10)
                stream.sendall(f"POST {self.path} HTTP/1.1\r\nHost: pds.example.com\r\nTest-Visitor: 198.18.0.{index % 100 + 1}\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{{".encode())
                stream.setblocking(False)
                waits.register(stream, selectors.EVENT_READ, index)
                queue.append((time.monotonic(), stream, index))
                self.opened += 1
                self.open += 1
            del free[:200]
            for key, _ in waits.select(0 if free else 0.2):
                try:
                    said = key.fileobj.recv(100)
                except OSError as error:
                    said = type(error).__name__.encode()
                give_up(key.fileobj, key.data, said[9:12].decode(errors="replace") if said.startswith(b"HTTP/") else said[:30].decode(errors="replace") or "closed")
        for key in list(waits.get_map().values()):
            key.fileobj.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("server")
    for name, usual in (("-n", 6000), ("-p", 5000), ("-m", 6250), ("-s", 30)):
        parser.add_argument(name, type=int, default=usual)
    parser.add_argument("--again", type=float, default=0)
    parser.add_argument("--path", default="/echo")
    parser.add_argument("--loops", type=int, default=2)
    args = parser.parse_args()
    alone.go_alone()
    resource.setrlimit(resource.RLIMIT_NOFILE, (65536, resource.getrlimit(resource.RLIMIT_NOFILE)[1]))
    folder = pathlib.Path(tempfile.mkdtemp(prefix="places-"))
    made = []
    try:
        most = build(folder, args.m)
        port, server, unused = free_port(), free_port(), free_port()
        log = open(folder / "log", "w")
        more = {"LOOPS": str(args.loops), "CONNECTIONS": str(args.p), "CLIENT_HEADER": "CF-Connecting-IP", "CLIENT_CONNECTIONS": "200"}
        made.append(subprocess.Popen([*pin, args.server, str(server), "/dev/null"], env=os.environ | more, stdout=log))
        made.append(subprocess.Popen([*pin, folder / "relay", *most, "-in", f"{folder}/in=127.0.0.1:{server}", "-out", f"127.0.0.1:{unused}={folder}/none"], stderr=log))
        made.append(subprocess.Popen([*pin, folder / "tools", "edge", f"127.0.0.1:{port}", f"{folder}/in"], stderr=log))
        time.sleep(1.5)
        attack = Attack(port, args.n, args.path, args.again)
        attack.start()
        start = time.monotonic()
        while attack.opened < args.n and time.monotonic() < start + 60:
            time.sleep(0.05)
        print(f"{attack.opened} unfinished requests opened in {time.monotonic() - start:.1f} s")
        got, times = collections.Counter(), []

        def visit(method, body):
            end = time.monotonic() + args.s
            while time.monotonic() < end:
                began = time.monotonic()
                visitor = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
                try:
                    visitor.request(method, "/echo" if body else "/hello", body, {"Test-Visitor": "203.0.113.97", "Host": "pds.example.com"})
                    answer = visitor.getresponse()
                    answer.read()
                    got[method, answer.status] += 1
                except (OSError, http.client.HTTPException) as error:
                    got[method, type(error).__name__] += 1
                visitor.close()
                times.append((time.monotonic() - began, began - start))
                time.sleep(0.05)

        def upload():
            """A bad line that still has 40 KiB a second"""
            while time.monotonic() < start + args.s + 5:
                with socket.create_connection(("127.0.0.1", port), timeout=30) as stream:
                    try:
                        stream.sendall(b"POST /echo?max=1000000 HTTP/1.1\r\nHost: pds.example.com\r\nTest-Visitor: 203.0.113.98\r\nContent-Length: 409600\r\nConnection: close\r\n\r\n")
                        for _ in range(100):
                            stream.sendall(bytes(4096))
                            time.sleep(0.1)
                        got["slow upload", int(stream.makefile("rb").readline()[9:12])] += 1
                    except (OSError, ValueError) as error:
                        got["slow upload", type(error).__name__] += 1

        visitors = [threading.Thread(target=visit, args=it) for it in (("GET", None), ("GET", None), ("POST", b"{}"))] + [threading.Thread(target=upload)]
        for one in visitors:
            one.start()
        for one in visitors:
            one.join()
        attack.goes = False
        attack.join()
        times.sort()
        late = sorted((when, wait) for wait, when in times if wait > 0.5)
        print(f"honest: {dict(got)}, {times[len(times) // 2][0] * 1000:.0f} ms in the middle, {times[-1][0] * 1000:.0f} ms at most, {len(late)} of {len(times)} above half a second")
        print("those, in seconds: " + ", ".join(f"{wait:.1f} at {when:.0f}" for when, wait in late[:20]))
        print(f"unfinished: {attack.opened} opened in all, {attack.open} still there at the end; ended with {dict(attack.ended.most_common(5))}")
        # The relay says when it turned somebody away, and the stand-in when it got no answer.
        said = collections.Counter(re.sub(r"\d+", "N", line) for line in (folder / "log").read_text().splitlines())
        print("their log: " + "; ".join(f"{count} times {line!r}" for line, count in said.most_common(8)))
        for one in made:
            assert one.poll() is None, "one of the programs has ended"
        answers = {200, 502} if any("is full" in line or "temporarily unavailable" in line for line in said) else {200}
        good = all(what[1] in answers for what in got) and times[-1][0] < 5
        print("ok" if good else "FAILED")
        return 0 if good else 1
    finally:
        for one in made:
            one.terminate()
            one.wait()
        shutil.rmtree(folder)


if __name__ == "__main__":
    sys.exit(main())
