"""The network of tools/moves/run.py: a box with loopback and nothing else, in it an internet (internet/main.go) with names, TLS and mail, and the servers behind that."""

import atexit
import base64
import email
import email.policy
import functools
import http.client
import json
import os
import pathlib
import re
import secrets
import shutil
import signal
import ssl
import subprocess
import sys
import time
import types
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent), str(HERE.parent / "rig/crash")]
import paths  # noqa: E402

# Each name below it leads to this machine, and there is no way to where it really is. It isn't one of those that are kept for tests (.test, .example), as both servers refuse them elsewhere.
DOMAIN = "network.dev"
# These two have the names of the real ones, and plc.directory too. So a tool that treats them in a way of their own does so here, and what a page has to say of them can stay as it is.
# They lead to stand-ins on this machine like all other names, and Network looks first whether there is a way out.
SOCIAL, HOSTS = "bsky.social", "us-east.host.bsky.network"
INDIGO = pathlib.Path(os.environ.get("INDIGO") or paths.ROOT.parent / "indigo").resolve()
# Another PDS that accounts come from and go to, if there is a checkout of it (github.com/haileyok/cocoon)
COCOON = paths.COCOON.resolve() if (paths.COCOON / "cmd/cocoon").is_dir() else None
# Set for whoever is in the box
IN_BOX = "MOVES_BOX"
DIRECTORY, FOLLOWER, RELAY = 2582, 2584, 2470
ADDRESS = "104.16.0.1"


# It makes repositories of any size, and says what is in one.
IMPORT_TOOL = pathlib.Path(os.environ.get("IMPORT_TOOL", paths.ROOT / "tools/import"))


def build(work):
    """The programs that aren't ours to test."""
    env = os.environ | {"CGO_ENABLED": "0"}
    for name, folder, package, more in (("internet", HERE / "internet", ".", env), ("egress", paths.ROOT / "conformance", "./egress", env), ("relay", INDIGO, "./cmd/relay", os.environ | {"GOFLAGS": "-mod=readonly"})):
        subprocess.run([*paths.GENTLY, "go", "build", "-p", "4", "-trimpath", "-o", work / name, package], cwd=folder, env=more, check=True)
    if COCOON:
        # Without a version it takes itself for one that somebody works on.
        subprocess.run([*paths.GENTLY, "go", "build", "-p", "4", "-mod=readonly", "-ldflags", "-X main.Version=moves", "-o", work / "cocoon", "./cmd/cocoon"], cwd=COCOON, env=os.environ | {"CGO_ENABLED": "1"}, check=True)
    if IMPORT_TOOL.exists():
        subprocess.run([*paths.GENTLY, "go", "build", "-o", work / "import", "."], cwd=IMPORT_TOOL, env=env, check=True)


def resolvers():
    """Whom the programs of this machine ask for names. In the box all of these addresses are the internet's."""
    words = [line.split() for line in pathlib.Path("/etc/resolv.conf").read_text().splitlines()]
    return [one[1] for one in words if len(one) == 2 and one[0] == "nameserver" and ":" not in one[1]] or ["127.0.0.1"]


def enter_box(folder):
    """Runs this program once more in the network of a container that has loopback and nothing else, where it may add an address and listen on every port. A box of bwrap doesn't
    do for that where AppArmor takes such rights from it."""
    if folder.exists():
        shutil.rmtree(folder)
    (folder / "home").mkdir(parents=True)
    name = f"moves-{os.getpid()}"
    # Whoever stops this one stops all of it.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    # It ends by itself if nobody is left to end it.
    subprocess.run(["docker", "run", "--detach", "--rm", "--name", name, "--network", "none", "redis:7.0-alpine", "sleep", "7200"], check=True, stdout=subprocess.DEVNULL)
    try:
        pid = subprocess.run(["docker", "inspect", "-f", "{{.State.Pid}}", name], check=True, stdout=subprocess.PIPE, text=True).stdout.strip()
        inside = ["nsenter", "--preserve-credentials", "-U", "-n", "-t", pid]
        for address in [ADDRESS, *(one for one in resolvers() if not one.startswith("127."))]:
            subprocess.run([*inside, "ip", "addr", "add", f"{address}/32", "dev", "lo"], check=True)
        return subprocess.run([*inside, sys.executable, *sys.argv], env=os.environ | {IN_BOX: str(folder)}).returncode
    finally:
        subprocess.run(["docker", "rm", "--force", name], stdout=subprocess.DEVNULL)


class Answer:
    def __init__(self, status, headers, body):
        self.status, self.headers, self.body = status, headers, body

    def json(self):
        return json.loads(self.body)

    def __str__(self):
        return f"{self.status} {self.body[:300].decode(errors='replace')}"


class Refused(Exception):
    pass


class Site:
    """Somebody at a name, asked over TLS as a program on another machine would."""

    def __init__(self, network, host):
        self.network, self.host = network, host
        self.url = f"https://{host}"

    def ask(self, method, path, body=None, headers=(), timeout=900):
        line = http.client.HTTPSConnection(self.host, context=self.network.trust, timeout=timeout)
        try:
            line.request(method, path, body, dict(headers))
            answer = line.getresponse()
            return Answer(answer.status, answer.headers, answer.read())
        finally:
            line.close()

    def xrpc(self, nsid, body=None, token=None, kind="application/json", fine=True, **query):
        """A query, or a procedure if there is a body. b"" is a procedure without one. Raises Refused unless it is 200, or gives the answer if `fine` is false."""
        path = f"/xrpc/{nsid}" + (f"?{urllib.parse.urlencode(query, doseq=True)}" if query else "")
        headers = {"Authorization": token if token.startswith("Basic ") else f"Bearer {token}"} if token else {}
        if body is not None and body != b"":
            headers["Content-Type"] = kind
        if isinstance(body, dict):
            body = json.dumps(body, ensure_ascii=False).encode()
        answer = self.ask("GET" if body is None else "POST", path, body, headers)
        if not fine:
            return answer
        if answer.status != 200:
            raise Refused(f"{nsid} at {self.host}: {answer}")
        return answer.json() if answer.headers.get("content-type", "").startswith("application/json") else answer.body


class Network:
    def __init__(self, folder, work, cables=()):
        """`cables` are the interfaces that somebody has put in here on purpose, to another box without a way out."""
        self.folder, self.work, self.programs, self.ports = folder, work, {}, iter(range(3000, 3900))
        links = subprocess.run(["ip", "-o", "link"], stdout=subprocess.PIPE, text=True, check=True).stdout.splitlines()
        if [one.split(": ")[1].partition("@")[0] for one in links] != ["lo", *cables]:
            sys.exit("this network leads somewhere")
        (folder / "files").mkdir()
        self.places, self.txt = {}, {}
        self.set_places({})
        atexit.register(self.stop)
        self.run("internet", [work / "internet", folder, *resolvers()])
        self.wait(lambda: "ready" in self.log("internet"), "the internet")
        self.trust = ssl.create_default_context(cafile=folder / "ca.pem")
        self.trusts = {"SSL_CERT_FILE": str(folder / "ca.pem"), "NODE_EXTRA_CA_CERTS": str(folder / "ca.pem"), "GODEBUG": "netdns=go"}

    def set_places(self, more):
        self.places |= more
        text = "".join(f"{name} {to}\n" for name, to in self.places.items())
        (self.folder / "places.new").write_text(text)
        (self.folder / "places.new").replace(self.folder / "places")

    def set_txt(self, name, value):
        self.txt[name] = value
        if value is None:
            del self.txt[name]
        (self.folder / "txt.new").write_text("".join(f"{one} {said}\n" for one, said in self.txt.items()))
        (self.folder / "txt.new").replace(self.folder / "txt")

    def put_file(self, host, path, content):
        """What this name answers to everybody. `None` takes it away."""
        self.set_places({host: "files"})
        file = self.folder / "files" / host / path.lstrip("/")
        file.parent.mkdir(parents=True, exist_ok=True)
        if content is None:
            file.unlink(missing_ok=True)
        else:
            file.write_text(content if isinstance(content, str) else json.dumps(content))

    def run(self, name, command, env=None, cwd=None):
        base = {key: value for key, value in os.environ.items() if not key.startswith("DIAMONDBACK_")}
        with open(self.folder / f"{name}.log", "a") as log:
            self.programs[name] = subprocess.Popen([str(one) for one in command], env=base | (env or {}), stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, cwd=cwd)

    def log(self, name):
        return (self.folder / f"{name}.log").read_text(errors="replace")

    def wait(self, is_so, what, seconds=60):
        end, last = time.monotonic() + seconds, None
        while time.monotonic() < end:
            try:
                if found := is_so():
                    return found
            except (OSError, Refused, ValueError) as error:
                last = error
            for name, program in self.programs.items():
                if program.poll() is not None:
                    sys.exit(f"{name} has ended with {program.returncode}: {self.log(name)[-2000:]}")
            time.sleep(0.05)
        raise TimeoutError(f"{what} didn't come in {seconds} s" + (f": {last}" if last else ""))

    def end(self, name, how=signal.SIGTERM):
        program = self.programs.pop(name)
        program.send_signal(how)
        return program.wait(60)

    def bury(self):
        """Forgets the programs that have ended."""
        self.programs = {name: program for name, program in self.programs.items() if program.poll() is None}

    def stop(self):
        for program in self.programs.values():
            program.kill()

    # ---- Who is there

    def site(self, name):
        return Site(self, f"{name}.{DOMAIN}")

    def set_way(self, host, **how):
        """What it is like to ask this name: far, in milliseconds, rate, in bytes a second, cap and patience, unsaid=1 if no answer says how long it is, and aside=1 if it
        sends whoever wants a blob to another name (internet/main.go)."""
        if how.get("aside"):
            self.set_places({f"aside.{DOMAIN}": str(self.places[f"{host}.{DOMAIN}"]).split()[0]})
        self.set_places({name: " ".join([str(to).split()[0], *(f"{what}={value}" for what, value in how.items())]) for name, to in self.places.items() if name.lstrip(".") == f"{host}.{DOMAIN}"})

    def others(self):
        """The directory, the relay, and who follows it."""
        self.set_places({f"plc.{DOMAIN}": DIRECTORY, "plc.directory": DIRECTORY, f"relay.{DOMAIN}": RELAY, f"view.{DOMAIN}": FOLLOWER, f"mod.{DOMAIN}": FOLLOWER})
        self.run("others", ["node", HERE / "others.mjs", paths.REFERENCE.resolve(), DOMAIN], self.trusts | {"LARGE": str(self.folder / "large")})
        (self.folder / "relay").mkdir()
        self.run("relay", [self.work / "relay", "serve"], self.trusts | {
            "RELAY_PLC_HOST": f"https://plc.{DOMAIN}", "DATABASE_URL": f"sqlite://{self.folder}/relay/relay.sqlite", "RELAY_PERSIST_DIR": f"{self.folder}/relay/events", "RELAY_API_BIND": f"127.0.0.1:{RELAY}",
            "RELAY_METRICS_LISTEN": "127.0.0.1:2471", "RELAY_ADMIN_PASSWORD": "admin", "RELAY_DEFAULT_ACCOUNT_LIMIT": "10000", "RELAY_NEW_HOSTS_PER_DAY_LIMIT": "10000"}, cwd=self.folder)  # fmt: skip
        self.wait(lambda: self.site("plc").ask("GET", "/_health").status == 200, "the directory")
        self.wait(lambda: self.site("relay").ask("GET", "/xrpc/com.atproto.sync.listHosts").status == 200, "the relay")

    def crawl(self, server):
        answer = self.site("relay").xrpc("com.atproto.sync.requestCrawl", {"hostname": server.host}, fine=False)
        # Some ask for themselves as they start.
        if answer.status != 200 and b"already subscribed" not in answer.body and "already subscribed: " + server.host not in self.log("relay"):
            raise Refused(f"requestCrawl for {server.host}: {answer}")

    def seen(self, did):
        """What the one who follows the relay thinks of this account."""
        return json.loads(self.site("view").ask("GET", f"/?did={did}").body)

    def requests(self, after=0):
        lines = (self.folder / "requests").read_text().splitlines()
        return [one for one in map(json.loads, lines) if one["number"] > after]

    def last_request(self):
        return max([0, *(one["number"] for one in self.requests())])

    # ---- Mails

    def mails(self, address):
        found = []
        for file in sorted((self.folder / "mails").glob("[0-9]*[0-9]")):
            mail = email.message_from_bytes(file.read_bytes(), policy=email.policy.default)
            if mail["to"].addresses[0].addr_spec.lower() == address.lower():
                body = mail.get_body(("plain", "html"))
                found.append({"number": int(file.name), "subject": mail["subject"], "text": body.get_content(), "from": mail["from"].addresses[0].addr_spec})
        return found

    def code(self, address, words, before=0):
        """The code in the last mail to this address whose subject has these words."""

        def find():
            for mail in reversed(self.mails(address)):
                code = re.search(r"\b([A-Z2-7]{5}-[A-Z2-7]{5}|[A-Z2-7]{6}-[A-Z2-7]{6})\b", mail["subject"] + mail["text"])
                if mail["number"] > before and code and words.lower() in mail["subject"].lower():
                    return code[0]

        return self.wait(find, f"a mail to {address} about {words}", 20)

    def last_mail(self):
        return max([0, *(int(file.name) for file in (self.folder / "mails").glob("[0-9]*[0-9]"))])


class Server(Site):
    """A PDS. `kind` is ours, theirs or cocoon. `told` is the address that people have for it, and `names` what handles end with that it gives out."""

    # Whom a document names that names none of them
    nowhere = types.SimpleNamespace(url=f"https://nowhere.{DOMAIN}")

    def __init__(self, network, name, kind, binary=None, proxy="", more=None, host=None):
        super().__init__(network, host or f"{name}.{DOMAIN}")
        self.told, self.names = self.url, self.host
        self.name, self.kind, self.port, self.data = name, kind, next(network.ports), network.folder / name
        self.data.mkdir()
        self.password, self.rotation = secrets.token_hex(16), f"{secrets.randbits(250) + 1:064x}"
        self.admin = "Basic " + base64.b64encode(f"admin:{self.password}".encode()).decode()
        self.binary, self.more = binary, more or {}
        # What the subjects of its mails have in them
        self.words = {"sign-in": "2FA code", "confirm": "Email verification"} if kind == "cocoon" else {"sign-in": "sign-in", "confirm": "confirm"}
        # Where the TLS ends there is a proxy, perhaps with a limit of its own. All handles below the server's name lead there too.
        network.set_places({self.host: f"{self.port} {proxy}", f".{self.host}": f"{self.port} {proxy}"})
        self.start()

    def start(self):
        network, url = self.network, f"https://{self.host}"
        if self.kind == "ours":
            if f"{self.name}-egress" in network.programs:
                # Of its last life
                network.end(f"{self.name}-egress")
            egress = next(network.ports)
            network.run(f"{self.name}-egress", [network.work / "egress", "-listen", f"127.0.0.1:{egress}"], network.trusts | {"EGRESS_SMTP_URL": "smtp://127.0.0.1:25"})
            settings = {
                "HOSTNAME": self.host, "DATA": self.data / "data", "LISTEN": f"127.0.0.1:{self.port}", "EGRESS": f"127.0.0.1:{egress}", "PLC_URL": f"https://plc.{DOMAIN}", "PLC_WRITES": "true",
                "ADMIN_PASSWORD": self.password, "SESSION_SECRET": self.rotation[::-1], "ROTATION_KEY": self.rotation, "INVITE_REQUIRED": "false", "MAIL_FROM": f"pds@{self.host}", "OAUTH": "true",
                "CLIENT_HEADER": "X-Forwarded-For", "APPVIEW": f"did:web:view.{DOMAIN}", "CRAWLERS": f"https://relay.{DOMAIN}",
            }  # fmt: skip
            env = {f"DIAMONDBACK_{name}": str(value) for name, value in (settings | self.more).items()}
            network.run(self.name, [self.binary], env)
        elif self.kind == "cocoon":
            program = network.work / "cocoon"
            for what, file in (("create-rotation-key", "rotation.key"), ("create-private-jwk", "jwk.key")):
                if not (self.data / file).exists():
                    subprocess.run([program, what, "--out", self.data / file], check=True, stdout=subprocess.DEVNULL)
            settings = {
                "ADDR": f"127.0.0.1:{self.port}", "HOSTNAME": self.host, "DID": f"did:web:{self.host}", "ADMIN_PASSWORD": self.password, "SESSION_SECRET": self.rotation[::-1], "DB_NAME": self.data / "cocoon.db",
                "ROTATION_KEY_PATH": self.data / "rotation.key", "JWK_PATH": self.data / "jwk.key", "PLC_URL": f"https://plc.{DOMAIN}", "RELAYS": f"https://relay.{DOMAIN}", "REQUIRE_INVITE": "false",
                "FALLBACK_PROXY": f"did:web:view.{DOMAIN}#bsky_appview", "CONTACT_EMAIL": f"pds@{self.host}", "SMTP_HOST": "127.0.0.1", "SMTP_PORT": "25", "SMTP_USER": "pds", "SMTP_PASS": "pds", "SMTP_EMAIL": f"pds@{self.host}",
                "SMTP_NAME": "cocoon", "LOG_LEVEL": "info",
            }  # fmt: skip
            env = network.trusts | {f"COCOON_{name}": str(value) for name, value in (settings | self.more).items()}
            # It writes a file into the folder where it is started.
            network.run(self.name, [program, "run"], env, cwd=self.data)
        else:
            settings = {
                "PORT": self.port, "HOSTNAME": self.host, "ADMIN_PASSWORD": self.password, "JWT_SECRET": self.rotation[::-1], "DPOP_SECRET": self.rotation[::-1], "PLC_ROTATION_KEY_K256_PRIVATE_KEY_HEX": self.rotation,
                "DATA_DIRECTORY": self.data / "data", "BLOBSTORE_DISK_LOCATION": self.data / "blobs", "DID_PLC_URL": f"https://plc.{DOMAIN}", "INVITE_REQUIRED": "false",
                "BSKY_APP_VIEW_URL": f"https://view.{DOMAIN}", "BSKY_APP_VIEW_DID": f"did:web:view.{DOMAIN}", "MOD_SERVICE_URL": f"https://mod.{DOMAIN}", "MOD_SERVICE_DID": f"did:web:mod.{DOMAIN}",
                "EMAIL_SMTP_URL": "smtp://127.0.0.1:25", "EMAIL_FROM_ADDRESS": f"pds@{self.host}", "CRAWLERS": f"https://relay.{DOMAIN}", "RATE_LIMITS_ENABLED": "true",
            }  # fmt: skip
            (self.data / "data").mkdir(exist_ok=True)
            (self.data / "blobs").mkdir(exist_ok=True)
            env = network.trusts | {name if name == "NODE_OPTIONS" else f"PDS_{name}": str(value) for name, value in (settings | self.more).items()} | {"LOG_ENABLED": "true", "LOG_LEVEL": "info", "NODE_ENV": "production"}
            network.run(self.name, ["node", paths.REFERENCE.resolve() / "services/pds/index.ts"], env)
        network.wait(lambda: self.ask("GET", "/xrpc/_health").status == 200, url)

    def did(self):
        return self.xrpc("com.atproto.server.describeServer")["did"]

    def most_memory(self):
        """In MB, since it was started."""
        program = self.network.programs.get(self.name)
        if not program or program.poll() is not None:
            return 0
        status = pathlib.Path(f"/proc/{program.pid}/status").read_text()
        return int(status.partition("VmHWM:")[2].split()[0]) >> 10

    def invite(self):
        """A code for one account, or None if nobody needs one here."""
        if self.more.get("INVITE_REQUIRED") != "true":
            return None
        return self.xrpc("com.atproto.server.createInviteCode", {"useCount": 1}, self.admin)["code"]

    def again(self, how=signal.SIGKILL):
        self.network.end(self.name, how)
        self.start()


class Entryway(Site):
    """bsky.social: one name before several PDSs (entryway.mjs). `behind` has these."""

    did = f"did:web:{SOCIAL}"

    def __init__(self, network, names=("morel", "enoki")):
        super().__init__(network, SOCIAL)
        self.port, self.data = next(network.ports), network.folder / "entryway"
        self.data.mkdir()
        self.keys = {"JWT_KEY": f"{secrets.randbits(250) + 1:064x}", "PLC_KEY": f"{secrets.randbits(250) + 1:064x}"}
        self.public = json.loads(subprocess.run(self.command("public"), env=os.environ | self.keys, stdout=subprocess.PIPE, check=True).stdout)
        network.set_places({SOCIAL: self.port, f".{SOCIAL}": self.port})
        self.behind = [Behind(network, name, self) for name in names]
        self.start()

    def command(self, *more):
        return ["node", HERE / "entryway.mjs", paths.REFERENCE.resolve(), *more]

    def start(self):
        shards = [{"url": one.url, "did": f"did:web:{one.host}", "admin": one.password} for one in self.behind]
        settings = {
            "PORT": self.port, "HOSTNAME": SOCIAL, "SERVICE_HANDLE_DOMAINS": f".{SOCIAL}", "ADMIN_PASSWORD": "unused", "JWT_SECRET": "unused" * 5, "DPOP_SECRET": self.keys["JWT_KEY"][::-1],
            "PLC_ROTATION_KEY_K256_PRIVATE_KEY_HEX": self.keys["PLC_KEY"], "DATA_DIRECTORY": self.data, "BLOBSTORE_DISK_LOCATION": self.data / "blobs", "DID_PLC_URL": f"https://plc.{DOMAIN}", "INVITE_REQUIRED": "false",
            "EMAIL_SMTP_URL": "smtp://127.0.0.1:25", "EMAIL_FROM_ADDRESS": "noreply@bsky.app",
        }  # fmt: skip
        env = self.network.trusts | self.keys | {f"PDS_{name}": str(value) for name, value in settings.items()} | {"NODE_ENV": "production"}
        self.network.run("entryway", self.command(json.dumps(shards)), env)
        self.network.wait(lambda: self.ask("GET", "/xrpc/_health").status == 200, self.url)


class Behind(Server):
    """A PDS behind the entryway. People know only the address of that."""

    def __init__(self, network, name, entryway):
        self.entryway = entryway
        more = {
            "ENTRYWAY_URL": entryway.url, "ENTRYWAY_DID": entryway.did, "ENTRYWAY_JWT_VERIFY_KEY_K256_PUBLIC_KEY_HEX": entryway.public["jwt"], "ENTRYWAY_PLC_ROTATION_KEY": entryway.public["plc"],
            "SERVICE_HANDLE_DOMAINS": f".{SOCIAL}", "BLOB_UPLOAD_LIMIT": 52_428_800,
        }  # fmt: skip
        super().__init__(network, name, "theirs", more=more, host=f"{name}.{HOSTS}")
        self.told, self.names = entryway.url, SOCIAL

    def xrpc(self, nsid, *more, **query):
        return (self.entryway if nsid == "com.atproto.server.createAccount" else super()).xrpc(nsid, *more, **query)

    def did(self):
        return self.entryway.did


@functools.cache
def modules():
    """data.py and move.py's own reading of CAR files, trees and signatures, which has nothing of ours or the reference's in it."""
    import importlib.util

    spec = importlib.util.spec_from_file_location("surface_move", HERE.parent / "surface/move.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


