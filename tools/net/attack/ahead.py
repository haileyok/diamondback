#!/usr/bin/env python3
"""How much memory does a server hold at most if as many clients as it lets in all have a stuck answer, and send on behind it?

    tools/net/attack/ahead.py SERVER [--clients N] [--places N] [--loops N] [--memory BYTES] [--rounds N] [--one]

SERVER is a program from tools/net/tests/serve.rs. Each client asks for 100 MB and uploads 100 MB behind that request. In each round it first sends until both kernels are full, and then turns deaf (IP_MINTTL has its kernel throw away all that comes) and makes room for more
of the answer. So the server's kernel has no room, hears nothing of what it has sent, and the server reads ahead. All do so in the same second. --one: they are all one visitor, who may have 1,000 connections and 64 MiB in each loop. It has a loopback of its own (bwrap). Run it under tools/limited, with 16 GB.

It says how much the server's process held at most, and Linux for the server's sockets, how many clients were left, and how long a visitor waited who asked for something small each 0.1 s. The process may hold what `memory` says for each loop, and an eighth more for allocators and what isn't counted: exit status 1
if it was more."""
import argparse, os, pathlib, re, resource, socket, statistics, subprocess, sys, threading, time

import alone

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
import paths  # noqa: E402

MINTTL = 21


def held_by(process):
    """What the process holds now, and at most since the last call, in MB."""
    text = open(f"/proc/{process.pid}/status").read()
    with open(f"/proc/{process.pid}/clear_refs", "w") as it:
        it.write("5")
    return [int(re.search(rf"{name}:\s*(\d+)", text)[1]) // 1000 for name in ("VmRSS", "VmHWM")]


def sockets_of(port):
    """How many connections the server has, and what Linux holds for them, in MB: what came, and what is to go out."""
    lines = subprocess.run(["ss", "-tnmOH", "state", "established", f"sport = :{port}"], capture_output=True, text=True).stdout.splitlines()
    came, goes = (sum(int(re.search(rf"[(,]{name}(\d+)", line)[1]) for line in lines) // 1_000_000 for name in ("r", "w"))
    return len(lines), came, goes


def visit(port, waits, end):
    while not end.is_set():
        start, status = time.monotonic(), ""
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=20) as stream:
                stream.sendall(b"GET /hello HTTP/1.1\r\nHost: a\r\nX-Client: 203.0.113.9\r\nConnection: close\r\n\r\n")
                status = stream.recv(100)[9:12].decode()
        except OSError as error:
            status = type(error).__name__
        waits.append((time.monotonic() - start, status))
        time.sleep(0.1)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("server")
    for name, usual in (("clients", 4950), ("places", 5000), ("loops", 2), ("memory", 512 << 20), ("rounds", 6)):
        parser.add_argument(f"--{name}", type=int, default=usual)
    parser.add_argument("--one", action="store_true")
    args = parser.parse_args()
    alone.go_alone()
    resource.setrlimit(resource.RLIMIT_NOFILE, [resource.getrlimit(resource.RLIMIT_NOFILE)[1]] * 2)
    with socket.create_server(("127.0.0.1", 0)) as it:
        port = it.getsockname()[1]
    settings = {"LOOPS": args.loops, "CONNECTIONS": args.places, "MEMORY": args.memory, "CLIENT_HEADER": "X-Client"}
    if args.one:
        # As the program diamondback has it
        settings |= {"CLIENT_CONNECTIONS": 1000, "CLIENT_MEMORY": 64 << 20}
    server = subprocess.Popen([*paths.GENTLY, args.server, str(port), "/dev/null"], env=os.environ | {name: str(it) for name, it in settings.items()}, stdout=subprocess.DEVNULL)
    clients, piece, size = [], bytes(1 << 16), 100_000_000
    for index in range(args.clients):
        stream = socket.socket()
        for option in (socket.SO_SNDBUF, socket.SO_RCVBUF):
            stream.setsockopt(socket.SOL_SOCKET, option, 1 << 15)
        for wait in range(100):
            try:
                stream.connect(("127.0.0.1", port))
                break
            except ConnectionRefusedError:
                time.sleep(0.1)
        stream.setblocking(False)
        visitor = "198.51.100.2" if args.one else f"198.18.{index // 250}.{index % 250 + 1}"
        stream.send(f"GET /stream?n={size}&length={size} HTTP/1.1\r\nHost: a\r\nX-Client: {visitor}\r\n\r\nPOST /upload HTTP/1.1\r\nHost: a\r\nContent-Length: {size}\r\n\r\n".encode())
        clients.append(stream)
    before, waits, end = held_by(server)[0], [], threading.Event()
    visitor = threading.Thread(target=visit, args=(port, waits, end))
    visitor.start()
    most, most_of_linux, together = before, 0, 0
    for turn in range(args.rounds):
        until, has_moved = time.monotonic() + 1.2, True
        while time.monotonic() < until or has_moved and time.monotonic() < until + 10:
            has_moved = False
            for stream in clients:
                try:
                    while stream.send(piece):
                        has_moved = True
                except OSError:
                    pass
            time.sleep(0.05)
        full = sockets_of(port)
        for stream in clients:
            stream.setsockopt(socket.IPPROTO_IP, MINTTL, 255)
            try:
                stream.recv(1 << 16)
            except OSError:
                pass
        deaf = time.monotonic()
        time.sleep(1.2)
        count, came, goes = sockets_of(port)
        time.sleep(max(0, deaf + 2.4 - time.monotonic()))
        of_linux = max(came + goes, full[1] + full[2])
        now, high = held_by(server)
        most, most_of_linux, together = max(most, high), max(most_of_linux, of_linux), max(together, high + of_linux)
        print(f"round {turn}: {count} clients left; the process holds {now} MB, and {high} at most in this round; Linux {full[1]} + {full[2]} MB when all was full, {came} + {goes} after the look", flush=True)
        for stream in clients:
            stream.setsockopt(socket.IPPROTO_IP, MINTTL, 0)
    end.set()
    visitor.join()
    may = args.memory * args.loops * 9 // 8 // 1_000_000
    server.kill()
    statuses = {status: sum(it[1] == status for it in waits) for status in {it[1] for it in waits}}
    print(f"{args.clients} clients: the process held {before} MB before and {most} MB at most, and may hold {may}; Linux up to {most_of_linux} MB for its sockets, both together {together} in one round. A visitor: {statuses}, {statistics.median(it[0] for it in waits) * 1000:.0f} ms in the median, {max(waits)[0]:.2f} s at most")
    return most > may


if __name__ == "__main__":
    sys.exit(main())
