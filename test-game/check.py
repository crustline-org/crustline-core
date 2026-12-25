"""Plays the test game at the three levels of integration.

    cargo build --workspace
    make -C test-game
    python3 test-game/check.py target/debug

Everything runs on this machine, and every program is one that an owner or a
player would run. The names in brackets are tests of the architecture plan.
"""

import json
import os
import re
import select
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.append(str(HERE.parent / "tools" / "experiments"))

import rehearse
from rehearse import NETWORK, Failure, Hub, Machine, check, free_port, wait_for

LEVELS = ("L0", "L1", "L2")
GAME = "org.example.arena"
LOCAL = ("--allow-network", "127.0.0.0/8")


class Relay:
    """What sits between the players and a game server. It passes everything on.
    With a certificate, it decrypts the connection and encrypts it again."""

    def __init__(self, port):
        self.target = port
        self.certificate = None
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        self.seen = b""
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            player, _ = self.listener.accept()
            threading.Thread(target=self.connect, args=(player,), daemon=True).start()

    def connect(self, player):
        try:
            server = socket.create_connection(("127.0.0.1", self.target))
            if self.certificate:
                inside = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                inside.load_cert_chain(self.certificate)
                player = inside.wrap_socket(player, server_side=True)
                outside = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
                outside.check_hostname = False
                outside.verify_mode = ssl.CERT_NONE
                server = outside.wrap_socket(server)
        except OSError:
            player.close()
            return
        with player, server:
            self.copy(player, server)

    def copy(self, player, server):
        """One thread for both directions: an encrypted socket cannot be read and
        written at the same time."""
        other = {player: server, server: player}
        try:
            while True:
                waiting = [one for one in other if isinstance(one, ssl.SSLSocket) and one.pending()]
                for source in waiting or select.select(list(other), [], [])[0]:
                    # What has arrived may be for TLS itself, with no data in it.
                    source.settimeout(0)
                    try:
                        data = source.recv(4096)
                    except (BlockingIOError, ssl.SSLWantReadError):
                        continue
                    if not data:
                        return
                    self.seen += data
                    other[source].settimeout(5)
                    other[source].sendall(data)
        except OSError:
            pass


class Node(rehearse.Server):
    def create(self):
        super().create()
        self.token = self.run("crustd", "adapter", "add", "arena").strip()
        self.api_port, self.sign_in_port = free_port(), free_port()

    def serve(self, hub, port, game=GAME):
        self.start(
            "crustd", "run", "--hub", hub.address, "--name", self.directory.name,
            "--game", game, "--address", f"127.0.0.1:{port}",
            "--listen", f"127.0.0.1:{self.sign_in_port}",
            "--local-api", f"127.0.0.1:{self.api_port}",
        )  # fmt: skip

    def panel(self, path, body=None):
        """Does what the owner does in the panel."""
        link = re.search(r"http://\S+", self.run("crustd", "panel"))[0]
        panel, code = link.split("/#code=")
        session = post(f"{panel}/api/session", {"code": code})["session"]
        return post(f"{panel}/api/{path}", body, session)

    def ban(self, player, reason):
        self.panel("bans", {"player": player, "reason": reason})

    def players(self):
        return self.panel("players")["items"]


def post(url, body, session=None):
    headers = {"Content-Type": "application/json"}
    if session:
        headers["Authorization"] = f"Bearer {session}"
    data = None if body is None else json.dumps(body).encode()
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(urllib.request.Request(url, data, headers), timeout=10) as answer:
        content = answer.read()
    return json.loads(content) if content else None


class Arena(Machine):
    """A server of the test game."""

    def open(self, node, port, level, compat):
        file = self.directory / "compat.json"
        file.write_text(json.dumps(compat))
        self.process = subprocess.Popen(
            [HERE / "build" / "arena-server", str(port), level, file],
            env={
                **os.environ,
                "CRUSTLINE_TOKEN": node.token,
                "CRUSTLINE_NODE": f"127.0.0.1:{node.api_port}",
            },
            stdout=self.log,
            stderr=self.log,
        )
        wait_for("the game server starts", self.is_ready)

    def is_ready(self):
        check(self.process.poll() is None, "the game server has ended")
        return self.says("ready")

    def says(self, text):
        return text in (self.directory / "log.txt").read_text()


class Session:
    """A running game of a player."""

    def __init__(self, command, directory):
        self.lines = []
        self.process = subprocess.Popen(
            [str(part) for part in command],
            cwd=directory,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        for line in self.process.stdout:
            self.lines.append(line.rstrip("\n"))

    def hears(self, text):
        return any(text in line for line in self.lines)

    def expect(self, text):
        def happens():
            has_ended = self.process.poll() is not None
            check(self.hears(text) or not has_ended, f"no {text!r} in {self.lines}")
            return self.hears(text)

        wait_for(repr(text), happens)

    def say(self, text):
        self.process.stdin.write(text + "\n")
        self.process.stdin.flush()

    def end(self):
        """Closes the game and returns its exit code."""
        try:
            self.process.stdin.close()
        except BrokenPipeError:
            pass
        code = self.process.wait(timeout=rehearse.PATIENCE)
        self.reader.join()
        return code


class Person(rehearse.Player):
    def play(self, node, hub, level, *options, setup=None):
        nickname = self.directory.name.capitalize()
        return Session(
            [
                self.programs / "crustline", "launch", "--hub", hub.address, *LOCAL,
                "--nickname", nickname, "--setup", setup or HERE / "levels" / f"{level}-setup.json",
                *options, node.id, "--", HERE / "build" / "arena-client", level,
            ],
            self.directory,
        )  # fmt: skip

    def is_refused(self, reason, *arguments, **options):
        """The game does not start."""
        session = self.play(*arguments, **options)
        check(session.end() != 0, f"the game started: {session.lines}")
        check(session.hears(reason), f"{reason!r} is the reason: {session.lines}")
        check(not session.hears("WELCOME"), "the player did not enter")


def descriptor(level):
    return json.loads((HERE / "levels" / f"{level}-server.json").read_text())


def scenario(programs, base, machines):
    def machine(kind, name):
        machines.append(kind(programs, base, name))
        return machines[-1]

    hub = machine(Hub, "hub")
    hub.serve()
    alice, bob = machine(Person, "alice"), machine(Person, "bob")
    alice.create()
    bob.create()
    nodes, arenas, relays = {}, {}, {}
    for level in LEVELS:
        nodes[level], arenas[level] = machine(Node, f"node-{level}"), machine(Arena, f"arena-{level}")
        nodes[level].create()
        port = free_port()
        relays[level] = Relay(port)
        nodes[level].serve(hub, relays[level].port)
        arenas[level].open(nodes[level], port, level, descriptor(level))
    other = machine(Node, "other-game")
    other.create()
    other.serve(hub, 27015, "org.example.other")

    def catalog(*options):
        return alice.run("crustline", "servers", "--network", NETWORK, "--hub", hub.address, *options)

    ids = {node.id for node in (*nodes.values(), other)}
    wait_for("all servers are listed", lambda: all(one in catalog() for one in ids))
    check(other.id not in catalog("--game", GAME), "the other game is not offered")
    check(all(node.id in catalog("--game", GAME) for node in nodes.values()), "three servers")

    def descriptor_arrived(level):
        session = alice.play(nodes[level], hub, level)
        session.end()
        return not session.hears("not known")

    for level in LEVELS:
        wait_for(f"the descriptor of {level}", lambda: descriptor_arrived(level))
    yield "servers of three levels and of another game share a catalog [S-9]"

    for level in LEVELS:
        for own in LEVELS:
            if own != level:
                alice.is_refused("does not fit the server", nodes[level], hub, own)
        session = alice.play(nodes[level], hub, level)
        session.expect("WELCOME Alice")
        guest = bob.play(nodes[level], hub, level)
        guest.expect("WELCOME Bob")
        session.say("Hello from C")
        guest.expect("SAY Alice Hello from C")
        for one in (guest, session):
            check(one.end() == 0, f"the game ends well: {one.lines}")
    alice.is_refused("does not fit the server", other, hub, "L0")
    yield "every game enters its own server and no other one, at L0, L1 and L2 [S-9, R10-2]"

    visitor = Session(
        [HERE / "build" / "arena-client", "L0", "127.0.0.1", relays["L0"].port, "Guest"], base
    )
    visitor.expect("WELCOME Guest")
    visitor.end()
    yield "at L0, somebody without Crustline can play [R9-7]"

    unknown = descriptor("L0")
    unknown["adapter"]["id"] = "org.example.unknown"
    level_port = relays["L0"].target
    arenas["L0"].stop()
    arenas["L0"].open(nodes["L0"], level_port, "L0", unknown)

    def is_unknown():
        session = alice.play(nodes["L0"], hub, "L0")
        session.end()
        return session.hears("not known whether this game fits the server; unknown: adapter")

    wait_for("the new descriptor", is_unknown)
    before = sorted(alice.directory.rglob("*"))
    alice.is_refused("--accept-unknown", nodes["L0"], hub, "L0")
    check(sorted(alice.directory.rglob("*")) == before, "nothing was downloaded")
    session = alice.play(nodes["L0"], hub, "L0", "--accept-unknown")
    session.expect("WELCOME Alice")
    session.end()
    yield "an unknown adapter is neither downloaded nor accepted without asking [R9-3, R9-6]"

    relay = relays["L1"]
    token = re.search(rb"TOKEN ([A-Z2-7]{20})", relay.seen)[1]
    with socket.create_connection(("127.0.0.1", relay.target)) as thief:
        thief.sendall(b"TOKEN " + token + b"\n")
        check(thief.recv(100) == b"BYE refused\n", "a used token does not work")
    yield "at L1, a token works once"

    relay = relays["L2"]
    check(b"HELLO" not in relay.seen, "the connection is encrypted")
    relay.certificate = base / "thief.pem"
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "ed25519", "-nodes", "-subj", "/CN=thief",
         "-keyout", relay.certificate, "-out", base / "cert.pem"],
        check=True, capture_output=True,
    )  # fmt: skip
    with relay.certificate.open("a") as file:
        file.write((base / "cert.pem").read_text())
    session = alice.play(nodes["L2"], hub, "L2")
    check(session.end() != 0, f"the game gives up: {session.lines}")
    check(session.hears("proof: "), f"the player's program refuses: {session.lines}")
    check(b"CHALLENGE" in relay.seen, "the relay saw the sign-in")
    check(b"PROOF" not in relay.seen, "the relay got no proof")
    relay.certificate = None
    yield "at L2, somebody on the way who decrypts the connection gets nothing [R9-7]"

    for level in ("L1", "L2"):
        node, arena = nodes[level], arenas[level]
        keys = {player["nickname"]: player["player"] for player in node.players()}
        session = alice.play(node, hub, level)
        guest = bob.play(node, hub, level)
        session.expect("WELCOME Alice")
        guest.expect("WELCOME Bob")
        start = time.monotonic()
        node.ban(keys["Alice"], "Cheating")
        session.expect("BYE banned")
        seconds = time.monotonic() - start
        session.end()
        alice.is_refused("", node, hub, level)

        node.stop(abruptly=True)
        wait_for("the game server notices", lambda: arena.says('"code":-2'))
        guest.say("Still here")
        guest.expect("SAY Bob Still here")
        node.serve(hub, relays[level].port)
        wait_for("the panel is back", lambda: "http" in node.run("crustd", "panel", expect=None))
        node.ban(keys["Bob"], "Later")
        guest.expect("BYE banned")
        guest.end()
        yield (
            f"at {level}, a ban removes the player after {seconds * 1000:.0f} ms, "
            "also after a restart of the node"
        )

    for arena in arenas.values():
        process = arena.process
        start = time.monotonic()
        arena.stop()
        check(process.returncode == 0, "the game server ends well")
        check(time.monotonic() - start < 5, "the game server ends soon")
    yield "the game servers stop in good order"


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    programs = Path(sys.argv[1]).resolve()
    machines = []
    with tempfile.TemporaryDirectory() as directory:
        try:
            for result in scenario(programs, Path(directory), machines):
                print(f"passed: {result}", flush=True)
        except Failure as failure:
            for machine in machines:
                machine.log.flush()
                text = (machine.directory / "log.txt").read_text(errors="replace")
                print(f"--- {machine.directory.name}\n{text}", file=sys.stderr)
            sys.exit(f"FAILED: {failure}")
        finally:
            for machine in machines:
                machine.stop(abruptly=True)
                machine.log.close()


if __name__ == "__main__":
    main()
