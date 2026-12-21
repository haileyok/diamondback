#!/usr/bin/env python3
"""Who loses a place when the server runs out of them, and how long do new clients wait? Honest clients in six situations, all other places taken.

    tools/net/attack/shortage.py SERVER [--loops N] [late loops slow flood unread small]

SERVER is a program from tools/net/tests/serve.rs. Each situation has a server of its own on loopback, and they run at the same time, for two minutes, with up to 2 GB for each `unread`. They have a loopback of their own (bwrap). Exit status 0 if nobody honest lost anything:

late    The handler begins to read an upload only after 60 s. It then goes on at 300 KB or 1 MB a second.
loops   A server of 400 places with 1, 2, 4 and 8 loops: uploads that stand still, and requests that wait for their handler come in one after another. None of the uploads ends before 15 of 16
        places are taken in all.
slow    400 places. 450 half requests come each second, and each leaves after 0.9 s, so none of them is old. Uploads at 5 to 64 KB a second go on.
flood   4,000 places. 300 or 450 half requests come each second, and none ever closes. Honest visitors are answered, in the median within half a second and always within 5 s. At 600 to 800 a
        second there are no longer places enough, as each is somebody's for 0.3 s after its end.
unread  4,000 places, and either memory never runs out or it's what runs out first. 100 or 300 clients come each second, ask for a file of 2 MB, read nothing and never close. The
        kernels of the 100 take some 64 to 96 KiB of it, which pays for up to 24 s, those of the 300 hardly any. Visitors are answered as above, and downloads at 5 to 64 KB a second go on, or from 8 on if
        the client's kernel has the usual buffer: over loopback that one says only after each 64 KiB that it has room again.
small   4,000 places. 4,400 clients send a whole small request each 0.7 s, each on a connection that it keeps as long as it may, so none is ever idle for a second. Visitors are answered as above.

--loops says how many loops the server has where the situation doesn't, else 2."""
import argparse, collections, os, pathlib, resource, select, socket, statistics, subprocess, sys, tempfile, threading, time

import alone

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
import paths  # noqa: E402



def request(path, who, fields="", method="GET"):
    return f"{method} {path} HTTP/1.1\r\nHost: a\r\nX-Client: {who}\r\n{fields}\r\n".encode()


def status_of(stream, seconds):
    """The status of the answer, or what came instead of one."""
    stream.settimeout(seconds)
    got = b""
    try:
        while b"\r\n" not in got:
            piece = stream.recv(4096)
            if not piece:
                return got.decode(errors="replace") or "closed"
            got += piece
    except OSError as error:
        return type(error).__name__
    return got[9:12].decode()


def has_ended(stream):
    stream.setblocking(False)
    try:
        stream.recv(1, socket.MSG_PEEK)
        return True
    except BlockingIOError:
        return False
    except OSError:
        return True
    finally:
        stream.setblocking(True)


class Server:
    def __init__(self, args, places, loops=0, file="/dev/null", **more):
        loops = loops or args.loops
        with socket.create_server(("127.0.0.1", 0)) as it:
            self.port = it.getsockname()[1]
        settings = {"LOOPS": str(loops), "CONNECTIONS": str(places), "CLIENT_HEADER": "X-Client"}
        self.process = subprocess.Popen([*paths.GENTLY, args.server, str(self.port), file], env=os.environ | settings | more, stdout=subprocess.DEVNULL)
        end = time.monotonic() + 20
        while True:
            try:
                return self.open().close()
            except OSError:
                assert self.process.poll() is None and time.monotonic() < end, "the server doesn't start"
                time.sleep(0.05)

    def open(self, buffer=0, source=0):
        stream = socket.socket()
        if buffer:
            stream.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, buffer)
        stream.settimeout(60)
        # One address has too few ports for all that come and go.
        stream.bind((f"127.0.0.{source % 200 + 2}", 0))
        stream.connect(("127.0.0.1", self.port))
        return stream

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.kill()
        self.process.wait()


def late(args, pace):
    size, wait = 4_000_000, 60
    with Server(args, 32) as server:
        # The buffer is small, or loopback takes all of it before anybody reads.
        upload, start = server.open(16384), time.monotonic()
        upload.sendall(request(f"/upload?late={wait * 1000}", "10.1.1.1", f"Content-Length: {size}\r\n", "POST"))

        def send():
            try:
                for sent in range(0, size, pace // 20):
                    upload.sendall(bytes(min(pace // 20, size - sent)))
                    time.sleep(0.05)
            except OSError:
                pass

        threading.Thread(target=send, daemon=True).start()
        time.sleep(1)
        others = [server.open() for _ in range(34)]
        for index, stream in enumerate(others):
            stream.sendall(request(f"/later?ms={wait * 1000 + 30_000}", f"10.2.0.{index}"))
        status = status_of(upload, wait + 40)
        return f"an upload at {pace // 1000} KB/s whose handler begins after {wait} s", f"{status} after {time.monotonic() - start:.0f} s", status == "200"


def loops(args, count):
    places = 400
    with Server(args, places, count) as server:
        slow = [server.open() for _ in range(12)]
        for index, stream in enumerate(slow):
            stream.sendall(request("/echo", f"10.0.0.{index}", "Content-Length: 1000\r\n", "POST") + b"x")
        time.sleep(2)
        busy = []
        for index in range(places - 12):
            stream = server.open()
            stream.sendall(request("/later?ms=90000", f"10.{index // 200 + 1}.0.{index % 200}"))
            busy.append(stream)
            time.sleep(0.02)
            gone = sum(map(has_ended, slow))
            if gone:
                taken = 12 + len(busy)
                return f"{count} loops with {places} places in all", f"the first of 12 uploads ends when {taken} are taken", taken >= places * 15 // 16
        time.sleep(1)
        gone = sum(map(has_ended, slow))
        return f"{count} loops with {places} places in all", f"{gone} of 12 uploads ended", gone > 0


HALF = "/echo", "Content-Length: 1000\r\n", "POST", b"x"


def flood(server, rate, goes, stays, what=HALF, room=0):
    """Requests, so many a second, each from a client of its own that reads no answer. They leave after `stays` seconds, or never."""
    path, fields, method, body = what
    start, count, held = time.monotonic(), 0, collections.deque()
    while goes.is_set():
        while count < (time.monotonic() - start) * rate:
            count += 1
            try:
                stream = socket.socket()
                if room:
                    stream.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, room)
                stream.bind((f"127.0.0.{count % 200 + 2}", 0))
                stream.setblocking(False)
                if stream.connect_ex(("127.0.0.1", server.port)) not in (0, 115):
                    continue
                stream.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 4096)
                held.append([time.monotonic(), stream, request(path, f"10.{count // 62500 % 200 + 1}.{count // 250 % 250}.{count % 250}", fields, method) + body])
            except OSError:
                pass
        for it in list(held)[-2 * rate :]:
            if it[2]:
                try:
                    it[1].send(it[2])
                    it[2] = b""
                except BlockingIOError:
                    pass
                except OSError:
                    it[2] = b""
        while stays and held and held[0][0] < time.monotonic() - stays:
            held.popleft()[1].close()
        time.sleep(0.002)


def slow(args, _):
    paces = (5, 8, 12, 15, 20, 64)
    got = {}
    with Server(args, 400) as server:

        def upload(pace, index):
            size, stream = pace * 1000 * 20, server.open(8192)
            stream.sendall(request("/echo?max=5000000", f"10.250.{pace}.{index}", f"Content-Length: {size}\r\n", "POST"))
            try:
                for _ in range(200):
                    if has_ended(stream):
                        break
                    stream.sendall(bytes(pace * 100))
                    time.sleep(0.1)
            except OSError:
                pass
            got[pace, index] = status_of(stream, 20)

        uploads = [threading.Thread(target=upload, args=(pace, index)) for pace in paces for index in range(3)]
        for one in uploads:
            one.start()
        time.sleep(3)
        goes = threading.Event()
        goes.set()
        crowd = threading.Thread(target=flood, args=(server, 450, goes, 0.9))
        crowd.start()
        for one in uploads:
            one.join()
        goes.clear()
        crowd.join()
    said = ", ".join(f"{pace}: {' '.join(got[pace, index] for index in range(3))}" for pace in paces)
    return "uploads beside 450 young half requests a second, by KB/s", said, set(got.values()) == {"200"}


def visits(server, rate, crowd, seconds):
    """Visitors come beside this crowd, once it is there. Gives what they got, and whether that is good."""
    waits, got, goes = [], collections.Counter(), threading.Event()
    goes.set()
    crowd = threading.Thread(target=crowd, args=(goes,))
    crowd.start()
    time.sleep(4000 / rate + 3)
    end = time.monotonic() + seconds

    def visit(index):
        while time.monotonic() < end:
            start = time.monotonic()
            try:
                with server.open() as stream:
                    stream.sendall(request("/hello", f"10.250.0.{index}"))
                    got[status_of(stream, 30)] += 1
            except OSError as error:
                got[type(error).__name__] += 1
            waits.append(time.monotonic() - start)
            time.sleep(0.3)

    visitors = [threading.Thread(target=visit, args=(index,)) for index in range(8)]
    for one in visitors:
        one.start()
    for one in visitors:
        one.join()
    goes.clear()
    crowd.join()
    middle, most = statistics.median(waits), max(waits)
    return f"{dict(got)}, {middle:.2f} s in the median, {most:.2f} s at most", set(got) == {"200"} and middle < 0.5 and most < 5


def never_closed(args, rate):
    with Server(args, 4000) as server:
        said, good = visits(server, rate, lambda goes: flood(server, rate, goes, 0), 40)
    return f"visitors beside {rate} half requests a second that never close", said, good


def unread(args, value):
    rate, memory, room = value
    size, paces, got = 2_000_000, (5, 8, 12, 20, 64), {}
    with tempfile.NamedTemporaryFile(dir="/dev/shm") as file:
        file.write(bytes(size))
        file.flush()
        with Server(args, 4000, file=file.name, MEMORY=str(memory << 20)) as server:
            def download(pace, usual):
                """Reads at its pace for a minute, and then all that is left. Its kernel has the usual buffer, or a small one."""
                stream, came = socket.socket(), 0
                if not usual:
                    stream.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
                stream.settimeout(60)
                try:
                    stream.connect(("127.0.0.1", server.port))
                    stream.sendall(request("/file", f"10.251.{int(usual)}.{pace}", "Connection: close\r\n"))
                    start = time.monotonic()
                    while piece := stream.recv(65536 if time.monotonic() > start + 60 else pace * 100):
                        came += len(piece)
                        time.sleep(0 if time.monotonic() > start + 60 else max(0, came / pace / 1000 - (time.monotonic() - start)))
                    got[pace, usual] = "whole" if came > size else f"{came} bytes"
                except OSError as error:
                    got[pace, usual] = f"{type(error).__name__} after {came} bytes and {time.monotonic() - start:.0f} s"

            readers = [threading.Thread(target=download, args=(pace, usual)) for pace in paces for usual in (False, True) if pace > 5 or not usual]
            for one in readers:
                one.start()
            said, good = visits(server, rate, lambda goes: flood(server, rate, goes, 0, ("/file", "", "GET", b""), room), 50)
            for one in readers:
                one.join()
    downloads = ", ".join(f"{pace}: {got[pace, False]}, {got.get((pace, True), '-')}" for pace in paces)
    return f"visitors beside {rate} clients a second that ask for 2 MB and read nothing, {memory} MiB for each loop", f"{said}. Downloads by KB/s, with a small and the usual buffer: {downloads}", good and set(got.values()) == {"whole"}


def small(args, every):
    places, clients = 4000, 4400
    sent = [os.pipe() for _ in range(2)]

    def crowd(server, part, out):
        """This part of the clients, for a minute, and then says how many bytes they have sent in the second half of it."""
        poll, there, due = select.epoll(), {}, collections.deque()

        def come(index, at):
            stream = socket.socket()
            stream.bind((f"127.0.0.{index % 200 + 2}", 0))
            stream.setblocking(False)
            stream.connect_ex(("127.0.0.1", server.port))
            there[stream.fileno()] = stream, index
            poll.register(stream.fileno(), select.EPOLLIN)
            due.append((at, stream, index))

        begin, total = time.monotonic(), 0
        for index in range(part, clients, len(sent)):
            come(index, begin + index / clients * every)
        while (now := time.monotonic()) < begin + 60:
            while due and due[0][0] <= now:
                at, stream, index = due.popleft()
                if stream.fileno() < 0:
                    continue
                text = request("/hello", f"10.{index // 62500 + 1}.{index // 250 % 250}.{index % 250}")
                try:
                    stream.send(text)
                    total += len(text) * (now > begin + 30)
                except BlockingIOError:
                    pass
                except OSError:
                    continue
                due.append((max(at + every, now), stream, index))
            for number, _ in poll.poll(0.005):
                stream, index = there[number]
                try:
                    got = stream.recv(65536)
                except OSError:
                    got = b""
                if not got or b"Connection: close" in got:
                    del there[number]
                    stream.close()
                    come(index, time.monotonic() + every)
        os.write(out, str(total).encode())

    with Server(args, places) as server:
        crowds = []
        for part, (_, out) in enumerate(sent):
            crowds.append(os.fork())
            if not crowds[-1]:
                try:
                    crowd(server, part, out)
                finally:
                    os._exit(0)
        said, good = visits(server, clients / every, lambda goes: None, 40)
        for one in crowds:
            os.waitpid(one, 0)
    total = sum(int(os.read(it, 100)) for it, _ in sent)
    return f"visitors beside {clients} clients with a small request each {every} s, {total / 30_000:.0f} KB/s in all", said, good


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("server")
    parser.add_argument("--loops", type=int, default=2)
    parser.add_argument("which", nargs="*", default=["late", "loops", "slow", "flood", "unread", "small"])
    args = parser.parse_args()
    # `small` alone makes 220,000 connections.
    alone.go_alone()
    resource.setrlimit(resource.RLIMIT_NOFILE, (resource.getrlimit(resource.RLIMIT_NOFILE)[1],) * 2)
    situations = {"late": (late, (300_000, 1_000_000)), "loops": (loops, (1, 2, 4, 8)), "slow": (slow, (0,)), "flood": (never_closed, (300, 450)), "unread": (unread, ((300, 512, 4096), (100, 4096, 0))), "small": (small, (0.7, 0.2))}
    # Each in a process of its own, as Python has one thread at a time.
    children = []
    for name in args.which:
        run, values = situations[name]
        for value in values:
            out = tempfile.TemporaryFile("w+")
            child = os.fork()
            if child == 0:
                good = False
                try:
                    what, said, good = run(args, value)
                    print(f"{'ok    ' if good else 'FAILED'} {what}: {said}", file=out, flush=True)
                except BaseException as error:
                    print(f"FAILED {name} {value}: {error!r}", file=out, flush=True)
                os._exit(0 if good else 1)
            children.append((child, out))
    failed = 0
    for child, out in children:
        failed += os.waitpid(child, 0)[1] != 0
        out.seek(0)
        print(out.read(), end="", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
