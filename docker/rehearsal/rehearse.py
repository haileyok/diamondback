#!/usr/bin/env python3
"""Goes through docs/DOCKER.md with everything around it, in a network without a way out: from an empty folder to a server with people on it, and what may happen to one.

    deploy/edge/build; docker/build --proved FOLDER
    REFERENCE=CHECKOUT INDIGO=CHECKOUT IMAGE=NAME EDGE=FILE PROGRAM=FILE [OTHER_IMAGE=NAME] [MOOVER=CHECKOUT] docker/rehearsal/rehearse.py [--only WORD..] [--list] [--folder PATH]

The compose project is the one of this folder with the .env of the page. Only four things are other ones, and compose.override.yaml of the rehearsal has them: whose network it is, who signs certificates,
and where Cloudflare is. cloudflared is the real one and gets a token, and deploy/edge is in Cloudflare's place (EDGE names what deploy/edge/build has made) and sends it the routes, as from the dashboard.
The internet, the PLC directory, the relay, the reference PDS and the tools are those of tools/moves, whose README says what else is needed. Two more are here (others/): a mail server that wants
TLS and a password, and somebody who knows which address this home has. The bucket is tools/backup/bucket.py. PROGRAM is a build of the server for those that stand elsewhere, and OTHER_IMAGE another image for the
update. NAME (default: diamondback-rehearsal) goes before the names of all containers, and PROCESSORS says which ones the server may use.

There are two networks and a cable between them. In one is the world, with every address that there is, and in the other the compose project, behind its own fence.

The parts run in their order, as each goes on with what the one before has left. The exit status is 1 if something was wrong, and then all states and logs stay in PATH/run.
"""

import argparse
import base64
import concurrent.futures
import hashlib
import json
import os
import pathlib
import re
import secrets
import shutil
import signal
import struct
import subprocess
import sys
import tarfile
import threading
import time
import traceback
import urllib.parse
import uuid

sys.dont_write_bytecode = True
HERE = pathlib.Path(__file__).resolve().parent
DOCKER = HERE.parent
ROOT = DOCKER.parent
os.environ["COCOON"] = "/nobody/is/asked/about/cocoon"
sys.path[:0] = [str(ROOT / "tools"), str(ROOT / "tools/moves")]
import network as net  # noqa: E402
import paths  # noqa: E402
import run as moves  # noqa: E402
from network import DOMAIN, Refused  # noqa: E402
from run import NOW, POST, PNG, R, S, Y  # noqa: E402

NAME = os.environ.get("NAME", "diamondback-rehearsal")
HOST = f"ours.{DOMAIN}"
MAIL = f"smtp.{DOMAIN}"
USER, PASSWORD = f"postbox@{DOMAIN}", "$ome p@ss/w:rd #1%"
# What Cloudflare lets through in one request on most plans
CAP = 100_000_000
IN_BOX = "REHEARSAL_BOX"
UIDS = {"server": 10001, "egress": 10003, "tunnel": 65532}


# ---- The two networks


def docker(*words, fine=True, **more):
    ran = subprocess.run(["docker", *map(str, words)], capture_output=True, text=True, **more)
    if fine and ran.returncode:
        raise Refused(f"docker {' '.join(map(str, words))[:200]}: {ran.stderr.strip()[-600:]}")
    return ran if not fine else ran.stdout.strip()


def inside(name):
    pid = docker("inspect", "-f", "{{.State.Pid}}", f"{NAME}-{name}")
    # Whoever is in the box is in the same user namespace already.
    return ["nsenter", "--preserve-credentials", *([] if IN_BOX in os.environ else ["-U"]), "-n", "-t", pid]


def forget(folder):
    """Some of it belongs to users of containers."""
    if folder.exists():
        docker("run", "--rm", "--network", "none", "-v", f"{folder.parent}:/there", "redis:7.0-alpine", "rm", "-rf", f"/there/{folder.name}")


def enter(folder, keeps):
    """Makes the box with the world and the one for the project, and runs this program once more in the first."""
    forget(folder)
    (folder / "home").mkdir(parents=True)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    clean()
    try:
        for name in ("world", "wire", "wire2"):
            docker("run", "--detach", "--rm", "--name", f"{NAME}-{name}", "--network", "none", "--dns", "1.1.1.1", "--dns-search", ".", "--hostname", "diamondback", "redis:7.0-alpine", "sleep", "14400")
        world = inside("world")
        # The second is for a project beside the first.
        for name, cable, net_of in (("wire", "out", "10.9.9"), ("wire2", "out2", "10.9.10")):
            wire = inside(name)
            for line in (f"ip link add {cable} type veth peer name way", f"ip link set way netns {wire[-1]}", f"ip addr add {net_of}.1/24 dev {cable}", f"ip link set {cable} up"):
                subprocess.run([*world, *line.split()], check=True)
            for line in (f"ip addr add {net_of}.2/24 dev way", "ip link set way up", f"ip route add default via {net_of}.1"):
                subprocess.run([*wire, *line.split()], check=True)
        subprocess.run([*world, *"ip route replace local 0.0.0.0/0 dev lo table main".split()], check=True)
        status = subprocess.run([*world, sys.executable, *sys.argv], env=os.environ | {IN_BOX: str(folder)}).returncode
    finally:
        clean()
    if not status and not keeps:
        forget(folder)
    return status


def clean():
    """Everything whose name begins with ours, and nothing else."""
    names = [one for one in docker("ps", "--all", "--format", "{{.Names}}").splitlines() if one == NAME or one.startswith(f"{NAME}-")]
    if names:
        docker("rm", "--force", *names)
    for one in docker("volume", "ls", "--format", "{{.Name}}").splitlines():
        if one.startswith((f"{NAME}_", f"{NAME}-")):
            docker("volume", "rm", one)


# ---- The project


class Project:
    """A folder with compose.yaml and .env, as somebody has it on their machine."""

    def __init__(self, folder, settings, override=None):
        self.folder = folder
        folder.mkdir(parents=True, exist_ok=True)
        shutil.copy(DOCKER / "compose.yaml", folder)
        self.settings = {}
        # Settings that the present image doesn't know (`use`)
        self.aside = {}
        text = (DOCKER / ".env.example").read_text()
        (folder / ".env").write_text(text)
        self.set(**settings)
        if override:
            (folder / "compose.override.yaml").write_text(override)

    def set(self, **settings):
        """Writes these into .env, in the lines that are there. What `None` is given for goes."""
        text = (self.folder / ".env").read_text()
        for name, value in settings.items():
            line = "" if value is None else f"{name}='{value}'" if re.search(r"[ $#\"]", str(value)) else f"{name}={value}"
            text, found = re.subn(rf"^#?{name}=.*$", lambda _, line=line: line, text, count=1, flags=re.MULTILINE)
            if not found and line:
                text += line + "\n"
        (self.folder / ".env").write_text(text)

    def compose(self, *words, fine=True, **more):
        # Whoever types it has none of our variables.
        env = {name: value for name, value in os.environ.items() if name in ("PATH", "HOME", "DOCKER_HOST", "DOCKER_CONFIG", "XDG_RUNTIME_DIR", "DOCKER_CONTEXT")}
        ran = subprocess.run(["docker", "compose", "--progress", "plain", *map(str, words)], cwd=self.folder, env=env, capture_output=True, text=True, stdin=subprocess.DEVNULL, **more)
        with open(self.folder / "typed.log", "a") as log:
            log.write(f"$ docker compose {' '.join(map(str, words))}\n{ran.stdout}{ran.stderr}[{ran.returncode}]\n")
        if fine and ran.returncode:
            raise Refused(f"docker compose {' '.join(map(str, words))}: {(ran.stdout + ran.stderr).strip()[-1500:]}")
        return ran

    def pds(self, *words, fine=True):
        """docker exec NAME pds .., which wants no folder."""
        ran = docker("exec", NAME, "pds", *words, fine=False)
        with open(self.folder / "typed.log", "a") as log:
            log.write(f"$ docker exec {NAME} pds {' '.join(map(str, words))}\n{ran.stdout}{ran.stderr}[{ran.returncode}]\n")
        if fine and ran.returncode:
            raise Refused(f"pds {' '.join(map(str, words))}: {(ran.stdout + ran.stderr).strip()[-800:]}")
        return ran

    def setup(self, fine=False):
        ran = self.compose("run", "--rm", "setup", fine=fine)
        return ran.returncode, "\n".join(line for line in (ran.stdout + ran.stderr).splitlines() if line.startswith("setup: "))

    def use(self, image):
        """The server and its tools are this image's from here on. An older one refuses settings that it doesn't know, so what .env has only for newer ones goes, as the page says, and is back with an image
        that knows it. Gives those names, and what setup says then."""
        self.set(IMAGE=image, **self.aside)
        self.aside = {}
        status, said = self.setup()
        unknown = re.findall(r"^setup: WRONG +(\w+) is no setting", said, re.MULTILINE)
        if unknown:
            lines = dict(line.split("=", 1) for line in (self.folder / ".env").read_text().splitlines() if line.partition("=")[0] in unknown)
            self.set(**dict.fromkeys(unknown))
            self.aside = {name: value.strip("'") for name, value in lines.items()}
            status, said = self.setup()
        return unknown, status, said

    def keys(self):
        """Each key's sum, rights and owner, seen by a container, as nobody else may look."""
        said = docker("run", "--rm", "--network", "none", "-v", f"{self.folder}:/there:ro", "redis:7.0-alpine", "sh", "-c", "cd /there/keys && for one in *; do echo $one $(sha256sum <$one | cut -c1-64) $(stat -c '%a %u' $one); done")
        return {name: rest for name, _, rest in (line.partition(" ") for line in said.splitlines()) if name != "there-are-data"}


class Composed(net.Site):
    """Our server as the project runs it, for the tools of tools/moves/run.py."""

    kind, name = "ours", "ours"

    def __init__(self, network, project, host=HOST):
        super().__init__(network, host)
        self.told, self.names, self.project, self.data = self.url, host, project, project.folder
        self.words = {"sign-in": "sign-in", "confirm": "confirm"}
        self.more = {"INVITE_REQUIRED": "true"}
        self.binary = pathlib.Path(os.environ["PROGRAM"])

    def ask(self, method, path, body=None, headers=(), timeout=900):
        # Else all of this would be one visitor, and nobody lets one ask so much.
        return super().ask(method, path, body, dict(headers) | {"Test-Visitor": f"203.0.113.{secrets.randbelow(200) + 1}"}, timeout)

    def did(self):
        return self.xrpc(S + "describeServer")["did"]

    def invite(self):
        return self.project.pds("invite").stdout.strip()

    def most_memory(self):
        found = docker("exec", f"{NAME}-tunnel", "true", fine=False)  # there is no shell in there, so the host is asked
        pid = docker("inspect", "-f", "{{.State.Pid}}", NAME)
        group = pathlib.Path(f"/proc/{pid}/cgroup").read_text().strip().partition("::")[2]
        peak = pathlib.Path(f"/sys/fs/cgroup{group}/memory.peak")
        return int(peak.read_text()) >> 20 if found is not None and peak.exists() else 0

    @property
    def password(self):
        said = self.project.pds("keys").stdout
        return re.search(r"^admin-password +(\S+)$", said, re.MULTILINE)[1]

    @property
    def admin(self):
        return "Basic " + base64.b64encode(f"admin:{self.password}".encode()).decode()


class World(moves.World):
    """The network, with our server in a compose project behind Cloudflare."""

    def __init__(self, folder, work):
        self.network = network = net.Network(folder, work, ["out", "out2"])
        network.others()
        self.count, self.more, self.entryway = 0, {}, None
        self.work, self.edge = work, folder / "edge"
        self.edge.mkdir()
        self.port, self.bucket_port = 3990, 3991
        resolver = net.resolvers()[0]
        network.run("stand-ins", [work / "others", folder, resolver, "198.41.192.7:7844=127.0.0.1:7844", f"192.168.77.7:9000=127.0.0.1:{self.bucket_port}", f"127.0.0.1:{self.port}=unix:{self.edge}/visitors.sock"])
        network.wait(lambda: "ready" in network.log("stand-ins"), "the others")
        # Cloudflare: a tunnel, its token, and where its names lead
        its = {"AccountTag": secrets.token_hex(16), "TunnelSecret": base64.b64encode(secrets.token_bytes(32)).decode(), "TunnelID": str(uuid.uuid4())}
        (self.edge / "credentials.json").write_text(json.dumps(its))
        self.token = base64.b64encode(json.dumps({"a": its["AccountTag"], "t": its["TunnelID"], "s": its["TunnelSecret"]}).encode()).decode()
        self.route("http://localhost:2583")
        subprocess.run([os.environ["EDGE"], "ca", self.edge], check=True)
        self.cloudflare()
        network.set_places({HOST: f"{self.port} cap={CAP} patience=125", f".{HOST}": f"{self.port} cap={CAP} patience=125", MAIL: "files", f"bucket.{DOMAIN}": self.bucket_port, f"chat.{DOMAIN}": "files"})
        network.run("bucket", [sys.executable, "-B", ROOT / "tools/backup/bucket.py", "--port", self.bucket_port, "--folder", folder / "bucket"])
        # Whom the containers trust: the internet's authority and the mail server's
        (folder / "world.pem").write_text((folder / "ca.pem").read_text() + (folder / "mail-ca.pem").read_text())
        self.project = Project(folder / "project", self.settings(), self.override())
        self.ours = Composed(network, self.project)
        self.second = None
        more = {"BLOB_UPLOAD_LIMIT": moves.VIDEO}
        self.theirs = net.Server(network, "theirs", "theirs", more=more)
        network.crawl(self.theirs)
        self.bob = self.sign_up(self.theirs, "bob")
        self.post = self.theirs.xrpc(R + "createRecord", {"repo": self.bob.did, "collection": POST, "record": {"$type": POST, "text": "from bob", "createdAt": NOW}}, self.bob.token)

    def route(self, service, hosts=(HOST,)):
        """What the dashboard says of the tunnel."""
        routes = [{"hostname": name, "service": service} for host in hosts for name in (host, f"*.{host}")] + [{"service": "http_status:404"}]
        (self.edge / "config.json").write_text(json.dumps({"ingress": routes, "warp-routing": {"enabled": False}}))

    def cloudflare(self):
        self.network.run("edge", [os.environ["EDGE"], "serve", self.edge, self.edge / "credentials.json", self.edge / "visitors.sock", "1000", "127.0.0.1:7844"])
        self.network.wait(lambda: self.network.log("edge").rstrip().endswith("ready"), "Cloudflare")

    def settings(self):
        """What the page has one write into .env, and besides it only whose the network is."""
        return {
            "COMPOSE_PROJECT_NAME": NAME, "IMAGE": os.environ["IMAGE"], "PROCESSORS": os.environ.get("PROCESSORS", ""),
            "DIAMONDBACK_HOSTNAME": HOST, "TUNNEL_TOKEN": self.token, "DIAMONDBACK_CONTACT_EMAIL": f"keeper@{DOMAIN}",
            "SMTP_HOST": MAIL, "SMTP_USER": USER, "SMTP_PASSWORD": PASSWORD, "DIAMONDBACK_MAIL_FROM": f"pds@{DOMAIN}",
            "DIAMONDBACK_PLC_URL": f"https://plc.{DOMAIN}", "DIAMONDBACK_APPVIEW": f"did:web:view.{DOMAIN}", "DIAMONDBACK_CRAWLERS": f"https://relay.{DOMAIN}", "DIAMONDBACK_REPORTS_URL": f"https://mod.{DOMAIN}",
            # The whole evening is one hour for the directory.
            "PLC_WRITES_AN_HOUR": 500, "MAILS_AN_HOUR": 500, "MAILS_A_DAY": 2000,
        }  # fmt: skip

    def override(self, more="", wire="wire"):
        folder = self.network.folder
        return f"""services:
  network: {{ network_mode: "container:{NAME}-{wire}", hostname: !reset null, dns: !reset [], dns_search: !reset [] }}
  egress: {{ environment: {{ SSL_CERT_FILE: /world.pem }}, volumes: ["{folder}/world.pem:/world.pem:ro"] }}
  tunnel: {{ environment: {{ TUNNEL_EDGE: "198.41.192.7:7844", TUNNEL_CACERT: /edge.pem }}, volumes: ["{self.edge}/ca.pem:/edge.pem:ro"] }}
{more}"""

    def server(self, name):
        return {"theirs": self.theirs, "ours": self.ours}.get(name) or super().server(name)

    def ask_relay(self, server=None):
        """As docs/DOCKER.md has the operator do it. The server is away for minutes more than once in here, and by then the relay has given it up. The server asks it again by itself, but no more than some six
        times in an hour, and the many starts of this one have used those up. **Only where that is so**: "an outage, until the relay gives up" comes before that, and goes without this."""
        self.network.crawl(server or self.ours)

    def is_up(self, seconds=120):
        self.network.wait(lambda: self.ours.ask("GET", "/xrpc/_health").status == 200, "our server", seconds)

    def everything(self, people):
        """What each of them has, to compare it later."""
        found = {}
        for one in people:
            one.sign_in()
            has = self.contents(self.ours, one, one.token)
            found[one.did] = (has["records"], has["blobs"], has["wrong"], self.ours.xrpc("app.bsky.actor.getPreferences", token=one.token)["preferences"])
        return found


# ---- The parts

PARTS = {}


def part(words):
    def keep(run):
        PARTS[words] = run
        return run

    return keep


@part("mistakes in .env")
def mistakes(this):
    """Each of these is easy to make, and the message has to say what to do."""
    world = this.world
    base = world.network.folder / "mistakes"
    good = world.settings() | {"COMPOSE_PROJECT_NAME": f"{NAME}-mistake"}
    cut = world.token[:-30]
    cases = {
        "nothing filled in": ({"DIAMONDBACK_HOSTNAME": "pds.example.com", "TUNNEL_TOKEN": ""}, ["DIAMONDBACK_HOSTNAME is still the example's", "TUNNEL_TOKEN is missing", "Tunnel token"]),
        "no name": ({"DIAMONDBACK_HOSTNAME": ""}, ["DIAMONDBACK_HOSTNAME is missing", "such as pds.example.com"]),
        "a name with https": ({"DIAMONDBACK_HOSTNAME": f"https://{HOST}/"}, [f"DIAMONDBACK_HOSTNAME={HOST}", "without https://"]),
        "a name in capitals": ({"DIAMONDBACK_HOSTNAME": HOST.upper()}, [f"DIAMONDBACK_HOSTNAME={HOST}"]),
        "half a token": ({"TUNNEL_TOKEN": cut}, ["TUNNEL_TOKEN isn't a tunnel's token, or a part of it is missing"]),
        "the whole command": ({"TUNNEL_TOKEN": f"cloudflared tunnel run --token {world.token}"}, ["TUNNEL_TOKEN has the whole command in it"]),
        "a name with a mistake": ({"DIAMONDBACK_INVITES_REQUIRED": "false"}, ["DIAMONDBACK_INVITES_REQUIRED is no setting. Is it DIAMONDBACK_INVITE_REQUIRED?"]),
        "a name without its beginning": ({"BLOB_LIMIT": "5"}, ["BLOB_LIMIT is no setting. Is it DIAMONDBACK_BLOB_LIMIT?"]),
        "a value that the server doesn't take": ({"DIAMONDBACK_INVITE_REQUIRED": "yes"}, ["DIAMONDBACK_INVITE_REQUIRED has to be true or false"]),
        "a relay without https": ({"DIAMONDBACK_CRAWLERS": "bsky.network"}, ["DIAMONDBACK_CRAWLERS"]),
        "mail without a sender": ({"DIAMONDBACK_MAIL_FROM": ""}, ["DIAMONDBACK_MAIL_FROM is missing, and SMTP_HOST is set"]),
        "a password without a name": ({"SMTP_USER": ""}, ["SMTP_PASSWORD and SMTP_USER belong together"]),
        "a bucket without a key": ({"DIAMONDBACK_BACKUP_BUCKET": f"https://bucket.{DOMAIN}/b"}, ["DIAMONDBACK_BACKUP_ACCESS_KEY is missing", "DIAMONDBACK_BACKUP_SECRET_KEY is missing"]),
        "a bucket at home by its name": ({"DIAMONDBACK_BACKUP_BUCKET": "http://nas.lan:9000/b", "DIAMONDBACK_BACKUP_ACCESS_KEY": "a", "DIAMONDBACK_BACKUP_SECRET_KEY": "b"}, ["HOME_ADDRESSES, as 192.168.1.20:9000"]),
        "a folder in memory": ({"DATA_FOLDER": f"/dev/shm/{NAME}"}, ["is in memory (tmpfs)", "Is the disk there that you mean?"]),
        "a folder that isn't ours to give": ({"DATA_FOLDER": "/srv"}, ["DATA_FOLDER (/srv) can't be given to the server's user", "chown -R 10001:10001 /srv"]),
        "a limit that is none": ({"MAILS_AN_HOUR": "many"}, ["MAILS_AN_HOUR has to be a number"]),
        "a folder with something else in it": ({"DATA_FOLDER": str(base / "photos")}, ["has something else in it already, such as \"holidays.jpg\""]),
        "a folder for backups with something else in it": ({"BACKUP_FOLDER": str(base / "photos")}, ["BACKUP_FOLDER", "has something else in it already, such as \"holidays.jpg\""]),
        "a folder for the keys with something else in it": ({"KEYS_FOLDER": str(base / "photos")}, ["KEYS_FOLDER", "has something else in it already, such as \"holidays.jpg\""]),
    }  # fmt: skip
    base.mkdir()
    (base / "photos").mkdir()
    (base / "photos/holidays.jpg").write_text("me at the sea")
    for words, (wrong, expected) in cases.items():
        # Each has a name of its own, as `setup` remembers which rotation key a project has.
        name = words.replace(" ", "-")
        project = Project(base / name, good | {"COMPOSE_PROJECT_NAME": f"{NAME}-mistake-{len(name)}{name[-6:]}"} | wrong)
        status, said = project.setup()
        this.is_so(f"{words}: it is refused", status, 1)
        for text in expected:
            this.is_so(f"{words}: it says {text!r}", text in said or said)
        this.is_so(f"{words}: no secret is shown", [one for one in (PASSWORD, world.token, cut) if one in said], [])
    this.is_so("the photos are as they were", ((base / "photos").stat().st_uid, sorted(one.name for one in (base / "photos").iterdir())), (os.getuid(), ["holidays.jpg"]))
    shutil.rmtree(f"/dev/shm/{NAME}", ignore_errors=True)
    ran = project.compose("up", "--detach", fine=False)
    this.is_so("`up` ends and names setup", ran.returncode != 0 and "setup" in ran.stderr and "didn't complete successfully" in ran.stderr or ran.stderr)
    said = project.compose("logs", "setup").stdout
    this.is_so("and its log says why", "holidays.jpg" in said or said)
    project.compose("down")
    project.set(IMAGE="")
    ran = project.compose("up", "--detach", fine=False)
    this.is_so("without an image compose says where to write its name", "write the name of the image into .env, as docker/build has printed it" in ran.stderr or ran.stderr)


@part("from nothing to a server")
def from_nothing(this):
    world, project = this.world, this.world.project
    this.is_so("the folder has nothing but three files", sorted(one.name for one in project.folder.iterdir()), [".env", "compose.override.yaml", "compose.yaml"])
    status, said = project.setup()
    this.is_so("setup has nothing against it", status == 0 or said)
    this.is_so("it says what it has made, and to keep a copy", "made rotation-key, session-secret, admin-password, backup-key" in said and "COPY THAT FOLDER" in said or said)
    this.is_so("and that there is no backup", "THERE IS NO BACKUP" in said or said)
    for text in ("whom this server will talk to", f"plc.{DOMAIN}", "NOTHING THERE CAN EVER BE REMOVED", f"relay.{DOMAIN}", "DIAMONDBACK_ANY_SERVICE=false", "chmod 600 .env"):
        this.is_so(f"before the first start it says {text!r}", text in said or said)
    (project.folder / ".env").chmod(0o600)
    began = time.monotonic()
    project.compose("up", "--detach")
    world.is_up()
    this.notes.append(f"`docker compose up -d` took {time.monotonic() - began:.0f} s until visitors were answered")
    # At once: what still needs some seconds is no mistake.
    said = project.pds("state").stdout
    for text in ("ok     server", "the fence stands", "ok     egress    it answers", "connections with Cloudflare", f"https://{HOST} leads to this server", f"those below .{HOST} work by themselves", "THERE IS NONE"):
        this.is_so(f"the state says {text!r}", text in said or said)
    this.notes.append(said.replace("\n", " | "))


@part("its walls")
def walls(this):
    project = this.world.project
    for name, uid in (("", "10001:10001"), ("-egress", "10003:10003"), ("-tunnel", "65532:65532"), ("-network", "0:0")):
        its = json.loads(docker("inspect", NAME + name))[0]
        host = its["HostConfig"]
        rights = sorted(host["CapAdd"] or [])
        this.is_so(
            f"{name or 'server'}: who it is and what it may", (its["Config"]["User"], host["CapDrop"], rights, host["ReadonlyRootfs"], host["SecurityOpt"], host["PortBindings"] or {}, host["Privileged"], host["RestartPolicy"]["Name"], bool(host["Memory"]), bool(host["PidsLimit"])),
            (uid, ["ALL"], ["CAP_NET_ADMIN"] if name == "-network" else [], True, ["no-new-privileges:true"], {}, False, "always", True, True),
        )  # fmt: skip
        pids = docker("top", NAME + name, "-eo", "pid").split()[1:]
        for pid in pids:
            status = pathlib.Path(f"/proc/{pid}/status").read_text()
            found = {key: re.search(rf"^{key}:\s*(\S+)", status, re.MULTILINE)[1] for key in ("CapEff", "CapPrm", "CapAmb", "NoNewPrivs")}
            this.is_so(f"{name or 'server'}: process {pid} has no rights", found, {"CapEff": "0" * 16, "CapPrm": "0" * 16, "CapAmb": "0" * 16, "NoNewPrivs": "1"})
        if name in ("", "-egress"):
            program = pathlib.Path(f"/proc/{pids[-1]}/status").read_text()
            this.is_so(f"{name or 'server'}: two filters are over the program", re.search(r"^Seccomp_filters:\s*(\d+)", program, re.MULTILINE)[1], "2")
    status = pathlib.Path(f"/proc/{docker('top', NAME, '-eo', 'pid').split()[-1]}/status").read_text()
    # SIGXFSZ by confine, for a file that gets too long, and SIGPIPE by the program itself. The proof wants to know of each signal.
    this.is_so("which signals the program ignores", int(re.search(r"^SigIgn:\s*(\S+)", status, re.MULTILINE)[1], 16), 1 << 24 | 1 << 12)
    program = docker("top", NAME, "-eo", "pid,args").splitlines()
    this.is_so("the program isn't process 1 of its container", [line.split()[1] for line in program[1:]], ["/confine", "/diamondback"])
    labels = json.loads(docker("inspect", "-f", "{{json .Config.Labels}}", NAME))
    found = hashlib.sha256(pathlib.Path(f"/proc/{program[2].split()[0]}/exe").read_bytes()).hexdigest()
    this.is_so("the program that runs is the one of the label", found, labels["program"])
    seen = docker("inspect", NAME)
    this.is_so("no key is in what Docker shows of the server", [name for name, value in keys_of(project).items() if value in seen], [])
    # The fence, as somebody meets it who has taken over one of the programs
    places = ["127.0.0.1:2583", "127.0.0.1:2584", "127.0.0.1:2580", "104.16.0.1:443", "104.16.0.1:465", "104.16.0.1:80", "104.16.0.1:2584", "1.1.1.1:53", "198.41.192.7:7844", "10.9.9.1:443", "192.168.77.7:9000", "192.168.77.7:443", "10.9.9.1:7844", "169.254.169.254:53"]
    reached = {who: knock(uid, places) for who, uid in UIDS.items()}
    this.is_so("the server reaches the proxy and nobody outside", reached["server"], ["127.0.0.1:2583", "127.0.0.1:2584", "127.0.0.1:2580"])
    this.is_so("the proxy reaches the ports that it needs, and nobody at home", reached["egress"], ["127.0.0.1:2583", "127.0.0.1:2584", "127.0.0.1:2580", "104.16.0.1:443", "104.16.0.1:465", "1.1.1.1:53"])
    this.is_so("cloudflared reaches the server and Cloudflare, and not the proxy", reached["tunnel"], ["127.0.0.1:2583", "1.1.1.1:53", "198.41.192.7:7844"])
    fence = [*inside("wire"), "nft"]
    kept = subprocess.run([*fence, "list", "table", "inet", "diamondback"], capture_output=True, text=True, check=True).stdout
    this.is_so("the kernel has the rules", kept.count("policy drop"), 3)
    subprocess.run([*fence, "delete", "table", "inet", "diamondback"], check=True)
    without = {who: set(knock(uid, places)) - set(reached[who]) for who, uid in UIDS.items()}
    this.is_so("without the fence each of them gets to the bucket at home and further, so this would have been seen", all({"192.168.77.7:9000", "104.16.0.1:443"} <= places | set(reached[who]) for who, places in without.items()) or without)
    project.compose("restart", "network")
    this.world.is_up()
    this.is_so("and with the container of the network it is there again", knock(UIDS["server"], places), reached["server"])


def knock(uid, places):
    """Which of these somebody with this number can connect to, from the project's network."""
    script = """
import socket, sys
for one in sys.argv[1:]:
    host, port = one.split(":")
    try:
        socket.create_connection((host, int(port)), 1).close()
        print(one)
    except OSError:
        pass
"""
    ran = subprocess.run([*inside("wire"), "setpriv", f"--reuid={uid}", f"--regid={uid}", "--clear-groups", "/usr/bin/python3", "-I", "-c", script, *places], capture_output=True, text=True)
    if ran.returncode:
        raise Refused(f"nobody can knock: {ran.stderr}")
    return ran.stdout.split()


def keys_of(project, runs=True):
    said = project.pds("keys") if runs else project.compose("run", "--rm", "setup", "keys")
    return dict(line.split(None, 1) for line in said.stdout.splitlines() if line and not line.startswith("#"))


@part("the first accounts")
def first_accounts(this):
    world, network, project = this.world, this.world.network, this.world.project
    refused = world.ours.xrpc(S + "createAccount", {"handle": f"nobody.{HOST}", "email": f"nobody@mail.{DOMAIN}", "password": "x" * 20}, fine=False)
    this.is_so("nobody gets in without a code", (refused.status, "invite" in refused.body.decode().lower()), (400, True))
    before = network.last_mail()
    said = project.pds("account", f"anna.{HOST}", f"anna@mail.{DOMAIN}").stdout
    did, secret = re.search(r"DID +(\S+)", said)[1], re.search(r"password +(\S+)", said)[1]
    this.is_so("the DID is in the directory, and names this server", world.home(did), f"https://{HOST}")
    session = world.ours.xrpc(S + "createSession", {"identifier": f"anna.{HOST}", "password": secret})
    this.is_so("they can sign in", session["did"], did)
    world.ours.xrpc(S + "requestEmailConfirmation", b"", session["accessJwt"])
    code = network.code(f"anna@mail.{DOMAIN}", "confirm", before)
    world.ours.xrpc(S + "confirmEmail", {"email": f"anna@mail.{DOMAIN}", "token": code}, session["accessJwt"])
    this.is_so("the mail came with a code that is right", world.ours.xrpc(S + "getSession", token=session["accessJwt"])["emailConfirmed"])
    this.is_so("who has sent it", network.mails(f"anna@mail.{DOMAIN}")[-1]["from"], f"pds@{DOMAIN}")
    said = project.pds("password", f"anna.{HOST}").stdout
    new = re.search(r"password +(\S+)", said)[1]
    answers = [world.ours.xrpc(S + "createSession", {"identifier": did, "password": one}, fine=False).status for one in (secret, new)]
    this.is_so("`pds password` gives them another one, and the old one is over", answers, [401, 200])
    this.is_so("a mail that somebody tries by hand", "has taken it" in project.pds("mail", f"keeper@mail.{DOMAIN}").stdout)
    this.is_so("arrives", network.wait(lambda: network.mails(f"keeper@mail.{DOMAIN}"), "it", 10)[0]["subject"], f"A try from {HOST}")
    wrong = project.pds("password", f"nobody.{HOST}", fine=False)
    this.is_so("for somebody who isn't here it says so", wrong.returncode == 1 and "nobody here has the handle" in wrong.stderr or wrong.stderr)
    network.crawl(world.ours)
    world.alice = world.sign_up(world.ours, "alice")
    world.live(world.alice)
    world.is_known(world.alice)
    seen = network.seen(world.alice.did)
    this.is_so("whoever follows the relay has all of it, and found nothing wrong", (len(seen["records"]), seen["handle"], seen["wrong"]), (len(world.contents(world.ours, world.alice)["records"]), world.alice.handle, []))


@part("large files")
def large_files(this):
    """80 MB in one request, and what Cloudflare doesn't let through."""
    world, network, alice = this.world, this.world.network, this.world.alice
    alice.sign_in()
    data = b"\0\0\0\x18ftypmp42" + os.urandom(80_000_000 - 12)
    began = time.monotonic()
    video = world.ours.xrpc(R + "uploadBlob", data, alice.token, kind="video/mp4")["blob"]
    this.notes.append(f"80 MB went through in {time.monotonic() - began:.1f} s")
    alice.kinds[video["ref"]["$link"]] = "video/mp4"
    world.ours.xrpc(R + "createRecord", {"repo": alice.did, "collection": POST, "record": {"$type": POST, "text": "80 MB", "createdAt": NOW, "embed": {"$type": "app.bsky.embed.video", "video": video}}}, alice.token)
    back = world.ours.xrpc(Y + "getBlob", fine=False, did=alice.did, cid=video["ref"]["$link"])
    this.is_so("and came back as it was", back.body == data)
    file = network.folder / "large.mp4"
    file.write_bytes(data + data[:30_000_000])
    words = ["curl", "-sS", "--cacert", network.folder / "ca.pem", "-H", f"Authorization: Bearer {alice.token}", "-H", "Content-Type: video/mp4", "-H", "Expect:", "-X", "POST", "-T", file, f"{world.ours.url}/xrpc/{R}uploadBlob"]
    said = subprocess.run([str(one) for one in words], capture_output=True, text=True)
    this.is_so("110 MB don't get through, and it isn't the server that says so", "413 Request Entity Too Large" in said.stdout or said)


@part("signing in to an app")
def an_app(this):
    """PDS MOOver signs in at our server's page, in a browser, and takes the account away. So OAuth, PLC, mail, export and activation are all in it."""
    if not moves.MOOVER:
        this.notes.append("NOT TRIED: there is no MOOVER")
        return
    moves.simple("ours", "theirs", moves.with_moover)(this)


@part("moving in, by the page")
def moving_in(this):
    for word in ("in one command", "with curl"):
        moves.simple("theirs", "ours", moves.BY_PAGE[word])(this)
    fetched = moves.with_page("## With curl", "### The new server fetches it", (2, 4))
    moves.simple("theirs", "ours", fetched)(this)


@part("and away again")
def moving_out(this):
    moves.simple("ours", "theirs", moves.BY_PAGE["step by step"])(this)


@part("a repository of more than 100 MB, in pieces")
def pieces(this):
    tool = moves.with_page("## With curl", "### A repository that is larger than a proxy lets through", (2, 3))
    moves.large("ours", "ours", tool, records=int(os.environ.get("RECORDS", 400_000)))(this)


@part("a video of more than 100 MB, fetched by the server")
def fetched(this):
    world = this.world
    person = world.sign_up(world.theirs, "filmer")
    world.live(person, posts=3)
    world.film(person, 130_000_000)
    before = moves.remember(world, person)
    move = moves.Move(this, person, world.ours)
    moves.with_pull(move)
    moves.look(this, move, before)


@part("somebody else's service")
def any_service(this):
    """What Bluesky's app does for its chats: a request with atproto-proxy, for a service that no setting names."""
    world, network = this.world, this.world.network
    chat = f"chat.{DOMAIN}"
    document = {"id": f"did:web:{chat}", "service": [{"id": "#bsky_chat", "type": "BskyChatService", "serviceEndpoint": f"https://{chat}"}]}
    network.put_file(chat, "/.well-known/did.json", document)
    network.put_file(chat, "/xrpc/chat.bsky.convo.listConvos", {"convos": []})
    answer = world.ours.ask("GET", "/xrpc/chat.bsky.convo.listConvos", headers={"Authorization": f"Bearer {world.alice.sign_in()}", "atproto-proxy": f"did:web:{chat}#bsky_chat"})
    this.is_so("its answer comes back", (answer.status, answer.json()), (200, {"convos": []}))


@part("a restart while people write")
def restart(this):
    """By Docker's own command, and then a server that is killed, which Docker starts again."""
    world, project = this.world, this.world.project
    ends = lambda: project.compose("logs", "server").stdout.count("diamondback: stopped")  # noqa: E731
    first = ends()
    for how in ("docker compose restart server", "kill -9"):
        people = [world.sign_up(world.ours, "busy") for _ in range(4)]
        said, stop, lock, failed = {one.did: {} for one in people}, threading.Event(), threading.Lock(), []

        def write(person):
            number = 0
            while not stop.is_set():
                number += 1
                record = {"$type": POST, "text": f"number {number}", "createdAt": NOW}
                try:
                    answer = world.ours.xrpc(R + "createRecord", {"repo": person.did, "collection": POST, "record": record}, person.token, fine=False)  # noqa: B023
                    with lock:  # noqa: B023
                        if answer.status == 200:
                            said[person.did][answer.json()["uri"].removeprefix(f"at://{person.did}/")] = answer.json()["cid"]  # noqa: B023
                        else:
                            failed.append(answer.status)  # noqa: B023
                except OSError:
                    failed.append("cut off")  # noqa: B023
                # A relay takes only so many events from one server in an hour.
                time.sleep(0.06)

        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            for one in people:
                pool.submit(write, one)
            time.sleep(4)
            began = time.monotonic()
            if how == "kill -9":
                pid = docker("top", NAME, "-eo", "pid").split()[-1]
                os.kill(int(pid), signal.SIGKILL)
            else:
                project.compose("restart", "server")
            time.sleep(0.5)
            world.is_up()
            away = time.monotonic() - began
            time.sleep(4)
            stop.set()
        kept = {one.did: world.contents(world.ours, one)["records"] for one in people}
        lost = [key for did, its in said.items() for key, cid in its.items() if kept[did].get(key) != cid]
        total = sum(map(len, said.values()))
        this.is_so(f"{how}: nothing that was answered is lost", (lost, total > 200), ([], True))
        this.notes.append(f"{how}: away for {away:.1f} s, {total} writes were answered, {len(failed)} weren't: {sorted(set(map(str, failed)))}")
    this.is_so("the first time it ended in order, and the second it couldn't", ends() - first, 1)


@part("down and up")
def down_and_up(this):
    world, project = this.world, this.world.project
    before, sums = world.everything([world.alice]), project.keys()
    project.compose("down")
    this.is_so("nothing of it is left", [one for one in docker("ps", "--all", "--format", "{{.Names}}").splitlines() if one == NAME or one in (f"{NAME}-{it}" for it in ("setup", "egress", "tunnel", "network"))], [])
    project.compose("up", "--detach")
    world.is_up()
    said = project.compose("logs", "setup").stdout
    this.is_so("setup finds the keys and leaves them", "the keys are there, and stay as they are" in said or said)
    this.is_so("they are the same", project.keys(), sums)
    this.is_so("all is as it was", world.everything([world.alice]) == before)
    project.compose("up", "--detach")
    this.is_so("another `up` changes nothing", project.keys(), sums)


@part("an outage, until the relay gives up")
def outage(this):
    """The server alone brings it back, and nobody writes meanwhile. This wants to come early: see `ask_relay`."""
    world, network, project = this.world, this.world.network, this.world.project
    status = lambda: network.site("relay").xrpc(Y + "getHostStatus", hostname=HOST)["status"]  # noqa: E731
    this.is_so("the relay reads", status(), "active")
    project.compose("stop", "server")
    # It tries for some three minutes.
    network.wait(lambda: status() == "offline", "the relay's last try", 300)
    project.compose("up", "--detach")
    world.is_up()
    began = time.monotonic()
    # The server asks it after 1 to 1 1/2 minutes, or at once if it finds at its start that an account has gone elsewhere, as that is an event.
    network.wait(lambda: status() == "active", "the relay", 120)
    this.notes.append(f"the relay is back {time.monotonic() - began:.0f} s after the start")
    world.ours.xrpc(R + "createRecord", {"repo": world.alice.did, "collection": POST, "record": {"$type": POST, "text": "after the outage", "createdAt": NOW}}, world.alice.sign_in())
    world.is_known(world.alice)
    this.is_so("and hands on what comes then", network.seen(world.alice.did)["rev"], world.ours.xrpc(Y + "getLatestCommit", did=world.alice.did)["rev"])


@part("an update, and back")
def update(this):
    world, network, project = this.world, this.world.network, this.world.project
    other = os.environ.get("OTHER_IMAGE")
    if not other:
        this.notes.append("NOT TRIED: there is no OTHER_IMAGE")
        return
    program = lambda: docker("inspect", "-f", '{{index .Config.Labels "program"}}', NAME)  # noqa: E731
    before, first, now = world.everything([world.alice]), program(), os.environ["IMAGE"]
    unknown, status, said = project.use(other)
    if unknown:
        this.notes.append(f"the other image is an older one, and .env goes without {', '.join(unknown)}")
    this.is_so("setup says what will come, while the server goes on", (status, "The server first makes a copy of them" in said, "no copy was made" in said), (0, True, False))
    began = time.monotonic()
    project.compose("up", "--detach")
    world.is_up()
    this.notes.append(f"the update took {time.monotonic() - began:.0f} s")
    this.is_so("another program runs", program() != first)
    log = project.compose("logs", "server").stdout
    this.is_so("it made a copy of the data first", "First a copy of the data" in log and "the copy is whole" in log)
    this.is_so("all is as it was", world.everything([world.alice]) == before)
    late = world.sign_up(world.ours, "late")
    world.alice.sign_in()
    post = lambda text: world.ours.xrpc(R + "createRecord", {"repo": world.alice.did, "collection": POST, "record": {"$type": POST, "text": text, "createdAt": NOW}}, world.alice.token)  # noqa: E731
    made = post("written meanwhile")
    project.compose("restart", "server")
    world.is_up()
    this.is_so("another start makes no other copy", project.compose("logs", "server").stdout.count("the copy is whole"), 1)

    # Back, and nothing is lost
    project.use(now)
    project.compose("up", "--detach")
    world.is_up()
    this.is_so("the first program is back", program(), first)
    this.is_so("with what was written meanwhile", world.contents(world.ours, world.alice)["records"][made["uri"].removeprefix(f"at://{world.alice.did}/")], made["cid"])
    world.is_known(world.alice)

    # Back to the copy, by the page, and what was written since is put aside
    ran = project.compose("run", "--rm", "do", "back", fine=False)
    this.is_so("not while the server runs", ran.returncode != 0 and "docker compose stop server" in ran.stdout + ran.stderr or ran.stdout + ran.stderr)
    project.compose("stop", "server")
    # One from the day before besides, as after two updates
    there = lambda words: docker("run", "--rm", "--network", "none", "-v", f"{project.folder}/data/before:/there", "redis:7.0-alpine", "sh", "-c", f"cd /there && {words}")  # noqa: E731
    older = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(time.time() - 86400)) + f"-{first[:10]}"
    there(f"cp -a *-{first[:10]} {older}")
    token = world.alice.token
    said = project.compose("run", "--rm", "do", "back")
    this.is_so("it says that everybody has to sign in again", "ALL SESSIONS HAVE ENDED" in said.stdout + said.stderr and "Everybody has to sign in again" in said.stdout + said.stderr or said.stdout + said.stderr)
    this.is_so("it says where the newer data are", re.search(r"is in before/aside-\w+ and nowhere else", said.stdout + said.stderr) is not None or said.stdout + said.stderr)
    ran = project.compose("run", "--rm", "do", "back", fine=False)
    this.is_so("once more, as nobody is sure whether it was done, changes nothing", (ran.returncode, "So this is done" in ran.stdout + ran.stderr, there("ls").split().count(older)), (1, True, 1))
    project.compose("run", "--rm", "do", "back", "--further")
    this.is_so("and with --further it takes the older one", there("ls").split().count(older), 0)
    project.compose("up", "--detach")
    world.is_up()
    # A token of the server that went on without these data, which may name a number that comes again here
    this.is_so("nobody is signed in any more", world.ours.xrpc(S + "getSession", token=token, fine=False).status in (400, 401))
    world.alice.sign_in()
    this.is_so("all is as it was before the update", world.everything([world.alice]) == before)
    this.is_so("and who came since isn't there", world.ours.xrpc(Y + "getRepoStatus", did=late.did, fine=False).status, 400)
    this.is_so("their data are put aside", there("ls -d aside-*/store").count("/store"), 2)
    post("and this goes on")
    world.is_known(world.alice)
    this.is_so("whoever follows the relay goes on with it", network.seen(world.alice.did)["rev"], world.ours.xrpc(Y + "getLatestCommit", did=world.alice.did)["rev"])


@part("backups, and a restore into a new folder")
def backups(this):
    """To a bucket in the internet, to one at home, and to a folder. Then the data are gone."""
    world, network, project = this.world, this.world.network, this.world.project
    places = {
        "a bucket": {"DIAMONDBACK_BACKUP_BUCKET": f"https://bucket.{DOMAIN}/ours", "BACKUP_FOLDER": ""},
        "a bucket at home, and a folder": {"DIAMONDBACK_BACKUP_BUCKET": "http://192.168.77.7:9000/ours", "DIAMONDBACK_BACKUP_PREFIX": "at-home", "BACKUP_FOLDER": "./backup"},
    }
    keys = {"DIAMONDBACK_BACKUP_ACCESS_KEY": "key", "DIAMONDBACK_BACKUP_SECRET_KEY": "secret"}
    for number, (words, settings) in enumerate(places.items()):
        project.set(**keys, **settings)
        project.compose("up", "--detach")
        world.is_up()
        said = network.wait(lambda: (ran := project.pds("state", fine=False)).returncode == 0 and ran.stdout.count("ok     backup") > number and ran.stdout, "backups that are whole", 120)
        this.is_so(f"{words}: so many are well", said.count("ok     backup"), 1 + number)
        world.alice.sign_in()
        world.ours.xrpc(R + "createRecord", {"repo": world.alice.did, "collection": POST, "record": {"$type": POST, "text": f"before the disk goes, {number}", "createdAt": NOW}}, world.alice.token)
        before = world.everything([world.alice])
        time.sleep(4)
        checked = project.pds("check-backup", "--within", 10)
        this.is_so(f"{words}: `pds check-backup` says that all is there", "all that is needed is there" in checked.stdout + checked.stderr or checked.stdout + checked.stderr)
        project.compose("down")
        project.set(DATA_FOLDER=f"./data-{number + 2}")
        began = time.monotonic()
        restored = project.compose("run", "--rm", "do", "restore", "--no-wait")
        text = restored.stdout + restored.stderr
        this.is_so(f"{words}: it is there", "IS THERE, as" in text and text.rstrip().endswith("ALL IS THERE. Now: docker compose up -d") or text[-1500:])
        this.is_so(f"{words}: with the right keys", text.count("is the one that the old server had"), 3)
        project.compose("up", "--detach")
        world.is_up()
        this.notes.append(f"{words}: restored and up in {time.monotonic() - began:.0f} s")
        this.is_so(f"{words}: all is as it was", world.everything([world.alice]) == before)
        again = project.compose("run", "--rm", "do", "restore", fine=False)
        this.is_so(f"{words}: a second restore over that is refused", again.returncode != 0 and "has data already" in again.stdout + again.stderr or again.stdout + again.stderr)
        network.wait(lambda: project.pds("state", fine=False).stdout.count("ok     backup") == 1 + number, "a backup of the restored server", 200)


@part("a drill, beside the server that runs")
def drill(this):
    """By the page: a copy of three things in another folder."""
    world, project = this.world, this.world.project
    settings = (project.folder / ".env").read_text()
    other = Project(world.network.folder / "drill", {}, world.override(wire="wire2"))
    (other.folder / ".env").write_text(re.sub("^DATA_FOLDER=.*$", "DATA_FOLDER=./data", settings, flags=re.MULTILINE).replace(f"COMPOSE_PROJECT_NAME={NAME}", f"COMPOSE_PROJECT_NAME={NAME}-drill").replace("BACKUP_FOLDER=./backup", f"BACKUP_FOLDER={project.folder}/backup"))
    docker("run", "--rm", "--network", "none", "-v", f"{world.network.folder}:/there", "redis:7.0-alpine", "cp", "-a", f"/there/{project.folder.name}/keys", "/there/drill/")
    before = world.everything([world.alice])
    ran = other.compose("run", "--rm", "do", "restore", fine=False)
    said = ran.stdout + ran.stderr
    this.is_so("it restores, and says that the old server still runs", (ran.returncode != 0, "IS THERE, as" in said, "THE OLD SERVER STILL RUNS. What has come is in" in said), (True, True, True))
    ran = other.compose("run", "--rm", "do", "restore", fine=False)
    this.is_so("a second one doesn't take that for the server's data", "has data already" in ran.stdout + ran.stderr or ran.stdout + ran.stderr)
    # A backup that isn't whole: the last line and the status have to say it, as a program may be waiting for this command.
    docker("run", "--rm", "--network", "none", "-v", f"{world.network.folder}:/there", "redis:7.0-alpine", "sh", "-c", f"rm -rf /there/drill/data && cp -a /there/{project.folder.name}/backup /there/drill/broken && cd /there/drill/broken/log && rm $(find . -type f | sort | tail -n 2 | head -n 1)")
    other.set(DIAMONDBACK_BACKUP_BUCKET="", BACKUP_FOLDER="./broken")
    ran = other.compose("run", "--rm", "do", "restore", "--no-wait", fine=False)
    last = (ran.stdout + ran.stderr).rstrip().splitlines()[-1]
    this.is_so("where something is missing the last line says so, and the status is 4", (ran.returncode, "NOT ALL IS THERE: " in last) == (4, True) or (ran.returncode, last))
    this.notes.append(last)
    other.compose("down")
    this.is_so("the real one has noticed nothing", world.everything([world.alice]) == before)


@part("an empty folder in the place of the data")
def empty(this):
    """The disk isn't there after a restart, or somebody has written another path."""
    world, network, project = this.world, this.world.network, this.world.project
    was = re.search(r"^DATA_FOLDER=(.*)$", (project.folder / ".env").read_text(), re.MULTILINE)[1]
    project.compose("down")
    project.set(DATA_FOLDER="./nothing-here")
    process = threading.Thread(target=lambda: project.compose("up", "--detach", fine=False))
    process.start()
    said = network.wait(lambda: (text := docker("logs", NAME, fine=False)).returncode == 0 and "IS THE DISK THERE?" in text.stderr + text.stdout and text.stderr + text.stdout, "the message", 90)
    this.is_so("the server doesn't begin anew", "is served on" not in said)
    project.compose("down")
    process.join()
    # The disk had the keys on it, too.
    keys = re.search(r"^KEYS_FOLDER=(.*)$", (project.folder / ".env").read_text(), re.MULTILINE)[1]
    project.set(KEYS_FOLDER="./no-keys-here")
    status, said = project.setup()
    this.is_so("no second rotation key is made in an empty folder", (status, "and this project had one. IS THE DISK THERE?" in said, "made rotation-key" in said), (1, True, False))
    project.set(KEYS_FOLDER=keys)
    # One of the keys has gone, too.
    docker("run", "--rm", "--network", "none", "-v", f"{project.folder}:/there", "redis:7.0-alpine", "mv", "/there/keys/rotation-key", "/there/kept")
    project.set(DATA_FOLDER=was)
    status, said = project.setup()
    this.is_so("and without the rotation key nothing begins", status == 1 and "KEYS_FOLDER has no rotation-key, though there are data" in said or said)
    this.is_so("nor is a new one made", "rotation-key" not in project.keys())
    docker("run", "--rm", "--network", "none", "-v", f"{project.folder}:/there", "redis:7.0-alpine", "sh", "-c", "mv /there/kept /there/keys/rotation-key && chown 0:0 /there/keys/rotation-key && chmod 644 /there/keys/rotation-key")
    project.compose("up", "--detach")
    world.is_up()
    this.is_so("a copy that somebody has put back by hand is taken, and closed to others", project.keys().get("rotation-key", "").endswith(" 400 10001"))


@part("the backup's disk isn't there")
def no_disk(this):
    """Docker puts an empty folder of root's in the place of one that is missing, and a new backup would begin on the disk beneath."""
    world, network, project = this.world, this.world.network, this.world.project
    there = lambda words: docker("run", "--rm", "--network", "none", "-v", f"{project.folder}:/there", "redis:7.0-alpine", "sh", "-c", f"cd /there && {words}")  # noqa: E731
    size = lambda: int(there("find backup-disk backup -type f 2>/dev/null | wc -l"))  # noqa: E731
    # Docker by itself, as after a restart of the machine
    docker("stop", NAME)
    there("mv backup backup-disk")
    files = size()
    docker("start", NAME)
    world.is_up()
    said = project.pds("state", fine=False).stdout
    this.is_so("the server goes on, and its state says what is wrong", "WRONG  backup    BACKUP_FOLDER (./backup) doesn't belong to the server's user. IS THE DISK THERE?" in said or said)
    status, said = project.setup()
    this.is_so("setup refuses to begin a new one there", status == 1 and "BACKUP_FOLDER (./backup) is empty, and this server's backup was there. IS THE DISK THERE?" in said or said)
    status, said = project.setup()
    this.is_so("a second time too", status, 1)
    project.set(BACKUP_FOLDER="")
    this.is_so("without it in .env all goes on", project.setup()[0], 0)
    project.compose("up", "--detach")
    world.is_up()
    network.wait(lambda: "ok     backup    to http" in project.pds("state", fine=False).stdout, "the other backup", 120)
    this.is_so("and the state has nothing against that", project.pds("state", fine=False).returncode, 0)
    project.set(BACKUP_FOLDER="./backup")
    status, said = project.setup()
    this.is_so("and with it setup still knows that there was a backup", status == 1 and "this server's backup was there. IS THE DISK THERE?" in said or said)
    this.is_so("nothing was written there", size(), files)
    docker("stop", NAME)
    there("rmdir backup && mv backup-disk backup")
    project.compose("up", "--detach")
    world.is_up()
    network.wait(lambda: "ok     backup    to /backup" in project.pds("state", fine=False).stdout, "the backup in the folder", 120)
    this.is_so("once it is there again all is well", project.setup()[0], 0)


@part("somebody in the server's place")
def intruder(this):
    """What whoever has taken over the server gets out of the egress proxy, with the real walls around them, and though the proxy begins anew between the rounds."""
    world, network, project = this.world, this.world.network, this.world.project
    state = json.loads(docker("exec", f"{NAME}-egress", "/pds", "health", "egress", "--say"))
    limits = {"PLC_WRITES_AN_HOUR": state["writes"] + 5, "MAILS_AN_HOUR": state["mailsHour"] + 20, "MAILS_A_DAY": state["mailsDay"] + 30}
    fifth = max((limits["MAILS_AN_HOUR"] + 4) // 5, 3)
    project.set(**limits)
    project.compose("up", "--detach")
    world.is_up()
    first, mails = network.last_request(), network.last_mail()
    before = {one["number"] for one in network.requests()}
    project.compose("stop", "server")
    # The same program for Docker, and so for the copy before an update
    program = f"{world.work}/intruder:/diamondback:ro"
    project.compose("run", "--detach", "--no-deps", "--name", f"{NAME}-intruder", "--volume", program, "server")
    says = lambda: [json.loads(line) for line in docker("logs", f"{NAME}-intruder").splitlines() if line.startswith("{")]  # noqa: E731
    for number in range(4):
        network.wait(lambda number=number: len(says()) > number, f"round {number}", 180)
        if number == 1:
            docker("restart", f"{NAME}-egress")
        if number == 2:
            docker("kill", "--signal", "KILL", f"{NAME}-egress")
            docker("start", f"{NAME}-egress")
    network.wait(lambda: len(says()) == 5, "the end of it", 180)
    rounds = says()[:4]
    out = [one for one in network.requests(first) if one["method"] == "POST" and one["host"] == f"plc.{DOMAIN}" and one["number"] not in before]
    this.is_so("so many writes to the directory went out in all rounds together", (sum(one["writes"] for one in rounds), len(out)), (5, 5))
    this.is_so("and so many mails", (sum(one["mails"] for one in rounds), network.last_mail() - mails), (20, 20))
    this.is_so("one address got no more than a fifth", sum(one["toOne"] for one in rounds) <= fifth)
    this.is_so("nothing of it has ended the proxy", json.loads(docker("inspect", f"{NAME}-egress"))[0]["RestartCount"], 0)
    pid = docker("inspect", "-f", "{{.State.Pid}}", f"{NAME}-egress")
    group = pathlib.Path(f"/proc/{pid}/cgroup").read_text().strip().partition("::")[2]
    peak = int(pathlib.Path(f"/sys/fs/cgroup{group}/memory.peak").read_text()) >> 20
    this.is_so("and it stayed well below its 2 GB", peak < 1500 or peak)
    this.notes.append(f"it had {peak} MB at the most, while {[one['heldMB'] for one in rounds]} MB were sent to it, and says: {rounds[-1]['last'][:160]}")
    said = project.pds("state", fine=False)
    docker("rm", "--force", f"{NAME}-intruder")
    project.compose("up", "--detach")
    world.is_up()
    said = project.pds("state", fine=False).stdout
    this.is_so("the state says that both limits are reached", re.search(r"^WRONG  directory", said, re.MULTILINE) and re.search(r"^WRONG  mail", said, re.MULTILINE) and True or said)
    ran = project.pds("mail", f"keeper@mail.{DOMAIN}", fine=False)
    this.is_so("and a mail by hand says why it doesn't go", "NO MORE THAN" in ran.stderr and "MAILS_AN_HOUR" in ran.stderr or ran.stderr)
    # Somebody who asks for a new password hears of a failure, and not that a mail is on its way.
    answer = world.ours.xrpc(S + "requestPasswordReset", {"email": world.alice.email}, fine=False)
    this.notes.append(f"whoever asks for a new password then hears {answer}")
    project.set(PLC_WRITES_AN_HOUR=1000, MAILS_AN_HOUR=1000, MAILS_A_DAY=2000)
    project.compose("up", "--detach")
    world.is_up()


@part("another key for the backup")
def another_backup_key(this):
    """By the page. And first without its half, as people do."""
    world, network, project = this.world, this.world.network, this.world.project
    before = world.everything([world.alice])
    project.compose("run", "--rm", "setup", "new-key", "backup-key")
    project.compose("restart", "server")
    world.is_up()
    said = network.wait(lambda: (text := project.pds("state", fine=False).stdout).count("WRONG  backup") == 2 and text, "the state to say that this isn't as it should be", 60)
    this.is_so("in the old place it takes the old one's for a stranger's", said.count(": STRANGERS, and all from before"), 2)
    this.is_so("the server goes on", world.everything([world.alice]) == before)
    project.set(DIAMONDBACK_BACKUP_PREFIX="another", BACKUP_FOLDER="./backup-another")
    this.is_so("setup has nothing against another place", project.setup()[0], 0)
    project.compose("up", "--detach")
    world.is_up()
    network.wait(lambda: project.pds("state", fine=False).stdout.count("ok     backup") == 2, "backups with the new key", 200)
    checked = project.pds("check-backup", "--within", 10)
    this.is_so("and all is in them", "all that is needed is there" in checked.stdout + checked.stderr or checked.stdout + checked.stderr)


def round_of(this, words):
    """All accounts' DIDs, by `pds ask`: first a look, which sends nothing, and then for good. The answers to the look and to both ends."""
    project, network = this.world.project, this.world.network
    ask = lambda *more: json.loads(project.pds("ask", *more).stdout)  # noqa: E731
    ended = lambda *states: network.wait(lambda: (it := ask("/operator/identities"))["round"]["state"] in states and it, f"a round that is {states}", 240)  # noqa: E731
    began = ask("POST", "/operator/identities", json.dumps(words))
    look = ended("over")
    # The directory in this network doesn't say that it heeds If-Match, as plc.directory does. Then the server wants to hear that somebody knows better.
    ask("POST", "/operator/identities", json.dumps(words | {"send": True}))
    stands = ended("stands", "over")["round"]
    this.is_so("a directory that may not look at If-Match gets nothing", (stands["state"], "Nothing was sent" in stands.get("why", "")), ("stands", True))
    ask("POST", "/operator/identities", json.dumps(words | {"send": True, "anyway": True}))
    return began, look, ended("over")


@part("after a break-in")
def after_a_break_in(this):
    """By the page: back to a moment before it, and then other keys for everything. Afterwards nothing that somebody has carried away is good for anything."""
    world, network, project = this.world, this.world.network, this.world.project
    plc = lambda: network.site("plc").ask("GET", f"/{world.alice.did}/data").json()  # noqa: E731
    new_key = lambda *words: project.compose("run", "--rm", "setup", "new-key", *words)  # noqa: E731
    world.alice.sign_in()
    before, keys, was, token = world.everything([world.alice]), keys_of(project), plc(), world.alice.token
    # A moment, and what somebody else has written since
    time.sleep(3)
    moment = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    time.sleep(3)
    world.ours.xrpc(R + "createRecord", {"repo": world.alice.did, "collection": POST, "record": {"$type": POST, "text": "buy my coins", "createdAt": NOW}}, world.alice.token)
    time.sleep(5)
    project.compose("down")
    project.set(DATA_FOLDER="./data-from-before")
    said = project.compose("run", "--rm", "do", "restore", "--no-wait", "--before", moment)
    this.is_so("the data from before it are there", "ALL IS THERE" in said.stdout + said.stderr or said.stdout + said.stderr)
    project.compose("run", "--rm", "do", "renumber", "--old-has-ended")
    shown = re.search(r"^[0-9a-f]{64}$", new_key("rotation-key").stdout, re.MULTILINE)[0]
    this.is_so("the new rotation key is shown first, and nobody uses it", keys_of(project, runs=False)["rotation-key"], keys["rotation-key"])
    new_key("rotation-key", "--copied")
    for name in ("session-secret", "admin-password", "backup-key"):
        new_key(name)
    project.set(DIAMONDBACK_BACKUP_PREFIX="after", BACKUP_FOLDER="./backup-after")
    project.compose("up", "--detach")
    world.is_up()
    now = keys_of(project)
    this.is_so("all four are others", (now["rotation-key"], now["rotation-keys-before"], now["backup-keys-before"].split(",")[0], [now[one] != keys[one] for one in ("session-secret", "admin-password", "backup-key")]), (shown, keys["rotation-key"], keys["backup-key"], [True] * 3))
    this.is_so("an old session is over", world.ours.xrpc(S + "getSession", token=token, fine=False).status in (400, 401))
    this.is_so("all is as it was before it", world.everything([world.alice]) == before)
    network.wait(lambda: project.pds("state", fine=False).stdout.count("ok     backup") == 2, "backups with the new key", 200)
    _, look, sent = round_of(this, {"do": "rekey"})
    this.notes.append(f"the look: {look['round']['counts']}, and then {sent['round']['counts']}")
    this.is_so("nobody was refused", [name for name, count in sent["round"]["counts"].items() if count and name not in ("changed", "right", "elsewhere", "ended", "unknown", "its owner's")], [])
    after = plc()
    this.is_so("the DID has another rotation key and another signing key", (set(after["rotationKeys"]) & set(was["rotationKeys"]), after["verificationMethods"]["atproto"] != was["verificationMethods"]["atproto"], after["services"]), (set(), True, was["services"]))
    new_key("rotation-key", "--done")
    project.compose("restart", "server")
    world.is_up()
    this.is_so("the old one is gone", "rotation-keys-before" not in keys_of(project))
    # Each commit is signed anew, so only the records are the same.
    now = world.everything([world.alice])
    this.is_so("all that people have is as it was", now[world.alice.did][:2] == before[world.alice.did][:2] and now[world.alice.did][3] == before[world.alice.did][3])
    world.ask_relay()
    world.ours.xrpc(R + "createRecord", {"repo": world.alice.did, "collection": POST, "record": {"$type": POST, "text": "with another key", "createdAt": NOW}}, world.alice.sign_in())
    world.is_known(world.alice)
    seen = network.seen(world.alice.did)
    this.is_so("and others take the new key for right", (seen["rev"], seen["wrong"]), (world.ours.xrpc(Y + "getLatestCommit", did=world.alice.did)["rev"], []))
    wrong = project.pds("ask", "POST", "/operator/identities", "{send: true}", fine=False)
    this.is_so("what isn't JSON is told", wrong.returncode == 1 and "isn't JSON" in wrong.stderr or wrong.stderr)
    for path in ("/operator", "/operator/identities", "/xrpc/com.atproto.admin.getAccountInfo?did=" + world.alice.did):
        this.is_so(f"and from outside {path} wants the password", world.ours.ask("GET", path).status, 401)


@part("a wrong token, a wrong password, a wrong address")
def wrong_ones(this):
    """What setup can't know. `pds state` and `pds mail` say it."""
    world, network, project = this.world, this.world.network, this.world.project
    its = json.loads(base64.b64decode(world.token))
    project.set(TUNNEL_TOKEN=base64.b64encode(json.dumps(its | {"s": base64.b64encode(secrets.token_bytes(32)).decode()}).encode()).decode(), SMTP_PASSWORD="not the one")
    project.compose("up", "--detach")
    network.wait(lambda: "TUNNEL_TOKEN is from a tunnel that is gone" in project.pds("state", fine=False).stdout, "a word about the token", 60)
    ran = project.pds("mail", f"keeper@mail.{DOMAIN}", fine=False)
    this.is_so("a wrong password for the mails", ran.returncode == 1 and "The name or the password is wrong" in ran.stderr or ran.stderr)
    project.set(TUNNEL_TOKEN=world.token, SMTP_PASSWORD=PASSWORD, SMTP_PORT=587)
    project.compose("up", "--detach")
    world.is_up()
    this.is_so("mails go out by port 587 as well", "has taken it" in (ran := project.pds("mail", f"keeper@mail.{DOMAIN}", fine=False)).stdout or ran.stderr)
    for service, words in (("http://localhost:8080", "answers 502"), ("http://localhost:2584", "answers 502")):
        world.route(service)
        network.end("edge")
        world.cloudflare()
        network.wait(lambda: (project.pds("state", fine=False).stdout or "").count("connections with Cloudflare"), "the tunnel", 90)
        said = project.pds("state", fine=False).stdout
        this.is_so(f"a route to {service}", words in said and "has to lead to http://localhost:2583" in said or said)
        if service.endswith("2584"):
            letter = {"from": f"pds@{DOMAIN}", "to": f"spam@mail.{DOMAIN}", "subject": "spam", "text": "spam"}
            answer = world.ours.ask("POST", "/mail", json.dumps(letter).encode(), {"Content-Type": "application/json"})
            this.is_so("and with that nobody can have the egress proxy send mails", (answer.status, network.mails(f"spam@mail.{DOMAIN}")), (502, []))
    world.route("http://localhost:2583")
    network.end("edge")
    world.cloudflare()
    world.is_up()
    # Nobody has got to the server for some minutes.
    world.ask_relay()


@part("handles without a certificate")
def handles(this):
    """As with Cloudflare's free certificate: names below the server's own lead nowhere, and a TXT record does it."""
    world, network, project = this.world, this.world.network, this.world.project
    way = network.places.pop(f".{HOST}")
    network.set_places({})
    try:
        person = world.sign_up(world.ours, "plain")
        name = f"_atproto.{person.handle}"
        said = project.pds("state").stdout
        this.is_so("the state says that such names want a record", "note   handles" in said and "TXT record" in said or said)
        network.set_txt(name, f"did={person.did}")
        world.live(person, posts=3)
        world.is_known(person)
        seen = network.seen(person.did)
        this.is_so("with the record others take the handle for right", seen["handle"], person.handle)
    finally:
        network.set_places({f".{HOST}": way})


@part("a kernel that knows less")
def less(this):
    """Without Landlock, and without the right to put up a fence. It runs all the same, and says so."""
    world, network, project = this.world, this.world.network, this.world.project
    profile = network.folder / "no-landlock.json"
    calls = ["landlock_create_ruleset", "landlock_add_rule", "landlock_restrict_self"]
    profile.write_text(json.dumps({"defaultAction": "SCMP_ACT_ALLOW", "syscalls": [{"names": calls, "action": "SCMP_ACT_ERRNO", "errnoRet": 38}]}))
    more = "".join(f'  {name}: {{ security_opt: !override ["no-new-privileges:true", "seccomp={profile}"] }}\n' for name in ("setup", "server"))
    text = world.override(more).replace("network: { ", "network: { cap_add: !reset [], ")
    (project.folder / "compose.override.yaml").write_text(text)
    project.compose("up", "--detach")
    world.is_up()
    log = docker("logs", NAME, fine=False)
    this.is_so("its log says that there is no Landlock", "THIS KERNEL HAS NO LANDLOCK" in log.stderr + log.stdout)
    said = project.pds("state", fine=False).stdout
    this.is_so("and the state too", "the kernel has none, so the server's walls are fewer" in said or said)
    this.is_so("and that there is no fence", "THERE IS NO FENCE" in said or said)
    world.is_known(world.alice)
    before = world.everything([world.alice])
    this.is_so("all else is as before", before[world.alice.did][2] is None or before[world.alice.did][2])
    (project.folder / "compose.override.yaml").write_text(world.override())
    project.compose("up", "--detach")
    world.is_up()


class YubiKey:
    """What yubico.py knows of it, and what it types."""

    def __init__(self, file):
        self.public, self.private, self.aes, self.touches = secrets.token_hex(6), secrets.token_hex(6), secrets.token_hex(16), 0
        with open(file, "a") as known:
            known.write(f"{self.public} {self.private} {self.aes}\n")

    def __call__(self):
        self.touches += 1
        block = bytes.fromhex(self.private) + struct.pack("<HHBB", 1, 0, 0, self.touches) + secrets.token_bytes(2)
        crc = 0xFFFF
        for byte in block:
            crc ^= byte
            for _ in range(8):
                crc = crc >> 1 ^ (0x8408 if crc & 1 else 0)
        block += struct.pack("<H", ~crc & 0xFFFF)
        typed = subprocess.run(["openssl", "enc", "-aes-128-ecb", "-nopad", "-K", self.aes], input=block, stdout=subprocess.PIPE, check=True).stdout
        return (self.public + typed.hex()).translate(str.maketrans("0123456789abcdef", "cbdefghijklnrtuv"))


@part("YubiKeys")
def yubikeys(this):
    """The page's section of this name, and what the egress proxy lets out. Yubico is yubico.py."""
    world, network, project = this.world, this.world.network, this.world.project
    port, id_, secret, known = 3992, "4711", base64.b64encode(secrets.token_bytes(20)).decode(), network.folder / "yubikeys"
    key, codes = YubiKey(known), []
    network.run("yubico", [sys.executable, "-B", HERE / "yubico.py", port, id_, secret, known])
    network.set_places({"api.yubico.com": port})
    asked = lambda: network.log("yubico").count("\n")  # noqa: E731

    def touch():
        codes.append(key())
        return codes[-1]

    one = world.sign_up(world.ours, "yuki")
    form = lambda path, **fields: world.ours.ask("POST", path, urllib.parse.urlencode(fields).encode(), {"Content-Type": "application/x-www-form-urlencoded", "Origin": f"https://{HOST}"})  # noqa: E731
    enter = lambda code="", name=one.did, password=one.password: world.ours.xrpc(S + "createSession", {"identifier": name, "password": password, "authFactorToken": code}, fine=False)  # noqa: E731
    page = "/account/yubikeys"
    this.is_so("without the settings there are none", b"This server has no YubiKeys" in world.ours.ask("GET", page).body)

    project.set(DIAMONDBACK_YUBICO_ID=id_)
    status, said = project.setup()
    this.is_so("one setting alone is a mistake", status != 0 and "belong together" in said or said)
    project.set(DIAMONDBACK_YUBICO_ID=id_, DIAMONDBACK_YUBICO_KEY=secret)
    status, said = project.setup()
    this.is_so("both are right, and the key isn't shown", (status, secret in said), (0, False))
    project.compose("up", "--detach")
    world.is_up()

    ticket = lambda answer: (re.search(rb'name="ticket" value="([^"]+)"', answer.body) or [None, b""])[1].decode()  # noqa: E731
    shown = form(page, identifier=one.did, password=one.password, touch="")
    added = form(page + "/add", ticket=ticket(shown), name="on my keys", touch=touch())
    this.is_so("a key is added, by way of the proxy", (added.status, b"on my keys" in added.body, asked()), (200, True, 1))
    this.is_so("the password alone, then with a touch, then with that one again", [enter().status, enter(touch()).status, enter(codes[-1]).status], [401, 200, 400])
    # What strangers can have the server ask for by names of their own
    before = asked()
    for name in ("did:web:api.yubico.com", "did:web:api.yubico.com:wsapi:2.0:verify"):
        world.ours.xrpc("com.atproto.repo.describeRepo", repo=name, fine=False)
        world.ours.xrpc("com.atproto.identity.resolveDid", did=name, fine=False)
    this.is_so("no stranger has it ask there", asked() - before, 0)

    listed = project.pds("yubikey").stdout
    this.is_so("`pds yubikey` has them", one.did in listed and "on my keys" in listed or listed)
    this.is_so("`pds state` too", "1 account with one" in project.pds("state", fine=False).stdout)

    # The settings are gone
    project.set(DIAMONDBACK_YUBICO_ID="", DIAMONDBACK_YUBICO_KEY="")
    status, said = project.setup()
    this.is_so("setup says what that means", (status, "CAN'T SIGN IN" in said), (0, True))
    project.compose("up", "--detach")
    world.is_up()
    this.is_so("and then nobody gets in", [enter().status, enter(touch()).status], [503, 503])
    this.is_so("which `pds state` says", "WITH A YUBIKEY CAN'T SIGN IN" in project.pds("state", fine=False).stdout)

    other, now = os.environ.get("OTHER_IMAGE"), os.environ["IMAGE"]
    if not other:
        this.notes.append("NOT TRIED: an older program, as there is no OTHER_IMAGE")
    else:
        # Its setup says whether it knows them, and then it runs without.
        project.set(DIAMONDBACK_YUBICO_ID=id_, DIAMONDBACK_YUBICO_KEY=secret)
        unknown, _, _ = project.use(other)
        is_from_before = "DIAMONDBACK_YUBICO_ID" in unknown
        if not is_from_before:
            project.set(DIAMONDBACK_YUBICO_ID="", DIAMONDBACK_YUBICO_KEY="")
        project.compose("up", "--detach")
        world.is_up()
        if is_from_before:
            this.is_so("a program from before there were any lets nobody in", [enter().status, enter(touch()).status], [401, 401])
        else:
            this.is_so("another program that has them lets nobody in either", [enter().status, enter(touch()).status], [503, 503])
        new = re.search(r"password +(\S+)", project.pds("password", one.did).stdout)[1]
        there = enter(password=new)
        this.is_so("but for a new password" if is_from_before else "not even with a new password", there.status, 200 if is_from_before else 503)
        project.use(now)
        project.set(DIAMONDBACK_YUBICO_ID=id_, DIAMONDBACK_YUBICO_KEY=secret)
        project.setup()
        project.compose("up", "--detach")
        world.is_up()
        this.is_so("back again it needs the touch", [enter(password=new).status, enter(touch(), password=new).status], [401, 200])
        if is_from_before:
            old = json.loads(there.body)["refreshJwt"]
            this.is_so("and what began with the password alone is over", world.ours.xrpc(S + "refreshSession", b"", old, fine=False).status != 200)
        one.password = new
    project.set(DIAMONDBACK_YUBICO_ID=id_, DIAMONDBACK_YUBICO_KEY=secret)
    project.compose("up", "--detach")
    world.is_up()

    # Yubico isn't there
    network.set_places({"api.yubico.com": 3993})
    this.is_so("without Yubico nobody gets in", enter(touch(), password=one.password).status, 503)
    network.set_places({"api.yubico.com": port})
    said = project.pds("yubikey", one.did, "--remove").stdout
    this.is_so("the operator removes it", "PASSWORD ALONE IS ENOUGH" in said or said)
    this.is_so("and the password is enough", enter(password=one.password).status, 200)

    logs = "".join(ran.stdout + ran.stderr for ran in [project.compose("logs")]) + "".join(docker("exec", f"{NAME}{end}", "cat", "/proc/1/cmdline", fine=False).stdout for end in ("", "-egress"))
    # Nobody but root may look into the folder, and the search there takes many minutes.
    found, letters = set(), [one.encode() for one in [*codes, secret]]
    with subprocess.Popen(["docker", "run", "--rm", "--network", "none", "-v", f"{project.folder}:/there:ro", "redis:7.0-alpine", "tar", "-cf", "-", "-C", "/there", "."], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as ran:
        with tarfile.open(fileobj=ran.stdout, mode="r|") as files:
            for one in files:
                if one.isfile():
                    content = files.extractfile(one).read()
                    found |= {pathlib.Path(one.name).name for its in letters if its in content}
    this.is_so("no code, and not the secret, is in a log or a command line", [secret in logs, "&h=" in logs, *(code in logs for code in codes)].count(True), 0)
    this.is_so("and the secret is in .env alone, and no code in any file", found, {".env"})


@part("another address")
def moved(this):
    """By the page: a server gets another name, and its accounts go with it."""
    world, network, project = this.world, this.world.network, this.world.project
    new = f"moved.{DOMAIN}"
    before = world.everything([world.alice])
    project.set(DIAMONDBACK_HOSTNAME=new)
    status, said = project.setup()
    this.is_so("setup says what that means, and refuses", status == 1 and f"DIAMONDBACK_HOSTNAME is {new}, and until now this server was {HOST}" in said and f"DIAMONDBACK_HOSTNAMES_BEFORE={HOST}" in said or said)
    project.set(DIAMONDBACK_HOSTNAMES_BEFORE=HOST)
    status, said = project.setup()
    this.is_so("with the old name beside it that is meant", status == 0 or said)
    world.route("http://localhost:2583", (HOST, new))
    network.set_places({new: f"{world.port} cap={CAP} patience=125", f".{new}": f"{world.port} cap={CAP} patience=125"})
    network.end("edge")
    world.cloudflare()
    project.compose("up", "--detach")
    world.is_up()
    there = Composed(network, project, new)
    network.wait(lambda: there.ask("GET", "/xrpc/_health").status == 200, "the new name", 60)
    # By the page. What went out under the old name counts too, and the relay has to be there when the accounts change.
    world.ask_relay(there)
    this.is_so("until each DID was changed they name the old address", world.home(world.alice.did), f"https://{HOST}")
    began, _, _ = round_of(this, {})
    this.is_so("nobody else is at the old address", [one["answers"] for one in began["addressesBefore"]], ["this server"])
    this.is_so("then they name the new one", world.home(world.alice.did), f"https://{new}")
    handle = f"{world.alice.name}.{new}"
    this.is_so("and a handle below the old name is one below the new", world.document(world.alice.did)["alsoKnownAs"][0], f"at://{handle}")
    world.ours, world.alice.server, world.alice.handle = there, there, handle
    this.is_so("all else is as it was", world.everything([world.alice]) == before)
    there.xrpc(R + "createRecord", {"repo": world.alice.did, "collection": POST, "record": {"$type": POST, "text": "from the new address", "createdAt": NOW}}, world.alice.sign_in())
    world.is_known(world.alice)
    seen = network.seen(world.alice.did)
    this.is_so("others see them there", (seen["server"], seen["handle"], seen["status"]), (f"https://{new}", handle, "active"))
    this.is_so("the state asks for the new name", f"https://{new} leads to this server" in project.pds("state", fine=False).stdout)


@part("in the end")
def in_the_end(this):
    world, network, project = this.world, this.world.network, this.world.project
    said = network.wait(lambda: (ran := project.pds("state", fine=False)).returncode == 0 and ran.stdout, "a state without a complaint", 60)
    this.is_so("nothing is wrong", "WRONG" not in said)
    logs = project.compose("logs").stdout
    this.is_so("no log has a secret", [name for name, value in (keys_of(project) | {"the token": world.token, "the mail's password": PASSWORD}).items() if value in logs], [])
    this.is_so("no log has a visitor's address", re.findall(r"203\.0\.113\.\d+", logs)[:3], [])
    hosts = {one["host"] for one in network.requests() if one["agent"].startswith(("diamondback", "Go-http")) or not one["agent"]}
    this.notes.append(f"whom somebody without a browser's name has asked: {sorted(hosts)}")
    began = time.monotonic()
    project.compose("down")
    this.notes.append(f"`docker compose down` took {time.monotonic() - began:.0f} s")


# ---- All of it


def main():
    words = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    words.add_argument("--only", nargs="*", default=[], help="besides what always has to come first")
    words.add_argument("--list", action="store_true")
    words.add_argument("--folder", type=pathlib.Path, default=paths.WORK / "docker")
    words.add_argument("--keep", action="store_true", help="the states and logs of a run that went well, too")
    given = words.parse_args()
    if given.list:
        print("\n".join(PARTS))
        return 0
    base = given.folder.resolve()
    work, folder = base / "work", base / "run"
    if IN_BOX not in os.environ:
        for name in ("EDGE", "PROGRAM"):
            if not os.path.isfile(os.environ.get(name, "")):
                sys.exit(f"{name} has to name a file: see the top of this one")
        if not os.environ.get("IMAGE"):
            sys.exit("IMAGE has to be the name that docker/build has printed")
        work.mkdir(parents=True, exist_ok=True)
        net.build(work)
        for one in ("others", "intruder"):
            subprocess.run([*paths.GENTLY, "go", "build", "-trimpath", "-o", work / one, f"./rehearsal/{one}"], cwd=DOCKER, env=os.environ | {"CGO_ENABLED": "0", "GOFLAGS": "-mod=mod"}, check=True)
        if moves.MOOVER:
            moves.build_moover(work)
        return enter(folder, given.keep)
    # What the parts after these need
    first = ["from nothing to a server", "the first accounts"]
    chosen = [one for one in PARTS if not given.only or one in first or any(word in one for word in given.only)]
    world, bad = World(folder, work), 0
    for name in chosen:
        case, began = moves.Case(world, name), time.monotonic()
        try:
            PARTS[name](case)
        except Exception as error:  # noqa: BLE001
            case.wrong.append(f"{type(error).__name__}: {error}")
            case.wrong.append(traceback.format_exc())
        bad += bool(case.wrong)
        print(f"{'WRONG' if case.wrong else 'right'}  {name}: {case.checks} questions, {time.monotonic() - began:.0f} s", flush=True)
        for line in case.wrong:
            print(f"         {line}", flush=True)
        for line in case.notes:
            print(f"       . {line}", flush=True)
    print(f"{len(chosen) - bad} of {len(chosen)} parts went well")
    logs = [docker("logs", one, fine=False) for one in docker("ps", "--all", "--format", "{{.Names}}").splitlines() if one == NAME or one.startswith(f"{NAME}-")]
    (folder / "containers.log").write_text("\n".join(one.stdout + one.stderr for one in logs))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
