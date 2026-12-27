"""Signs players in to a real open.mp server and bans them from the owner panel.

    cargo build --workspace
    python3 adapters/open-mp/tests/check.py target/debug COMPONENT [DOWNLOADS]

The game server is the official release for Linux or Windows. The players are network
clients without a game, see samp_client.py. Everything else is what an owner and
a player would run. The server for Linux
needs 32-bit libraries, on Debian and Ubuntu libatomic1:i386 and libstdc++6:i386.
"""

import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.append(str(HERE.parents[2] / "tools" / "experiments"))

import rehearse
import samp_client
from rehearse import Failure, Hub, Machine, check, free_port, wait_for

GITHUB = "https://github.com/openmultiplayer"
SERVERS = f"{GITHUB}/open.mp/releases/download/v1.6.7.3218"
COMPILERS = f"{GITHUB}/compiler/releases/download/v3.10.11"
if sys.platform == "win32":
    SERVER = (
        f"{SERVERS}/open.mp-win-x86.zip",
        "db44b6cedc78e79fa4c7470ec81186ad9e880ad34529ae78fddfea70ec603223",
    )
    COMPILER = (
        f"{COMPILERS}/pawnc-3.10.11-windows.zip",
        "883fba1b2d0de5eef1ea4c4f9e6f50f6250e77159ab378e0658b8f4a3899d5fe",
    )
else:
    SERVER = (
        f"{SERVERS}/open.mp-linux-x86.tar.gz",
        "0f7bfe70bb68ea780fe24a910b69412046e53d10feb65a9d4a9de8ff1f7f1329",
    )
    COMPILER = (
        f"{COMPILERS}/pawnc-3.10.11-linux.tar.gz",
        "13977433acb1dfb23e3ec6354f622115d5073e97aced9395058a9db59d2564c2",
    )
RAKNET_SOURCES = "https://raw.githubusercontent.com/openmultiplayer/RakNet"
RAKNET = (
    f"{RAKNET_SOURCES}/64d8ddb14d3341436217a9a8815b9511016bb2fa/SAMPRakNet.cpp",
    "39b15fb3d8d1a8d0de61bf29d2e6607032263928ac80a3328719badd68d7c079",
)

PATIENCE = 10
NOBODY = "A" * 20
ONLY_CRUSTLINE = "This server is only for players who start the game with Crustline."
UNAVAILABLE = "This server cannot check Crustline sign-ins at the moment. Try again later."
USED = "Your sign-in is too old or was already used. Start the game with Crustline again."
ALREADY_HERE = "You are already in the game."


def download(source, directory: Path):
    url, expected = source
    file = directory / url.rsplit("/", 1)[1]
    if not file.exists():
        with urllib.request.urlopen(url, timeout=60) as answer:
            content = answer.read()
        check(hashlib.sha256(content).hexdigest() == expected, f"{url} has changed")
        file.write_bytes(content)
    return file


class Game(Machine):
    """An open.mp server with the component."""

    def __init__(self, base: Path, downloads: Path, component: Path):
        for source in (SERVER, COMPILER):
            shutil.unpack_archive(download(source, downloads), base)
        super().__init__(base / "Server", base, "game")
        self.directory = base / "Server"
        self.port = free_port("0.0.0.0", socket.SOCK_DGRAM)
        shutil.copy(component, self.directory / "components" / component.name)
        compiler = next(base.glob("pawnc-*"))
        includes = (self.directory / "qawno" / "include", HERE.parent)
        result = subprocess.run(
            [
                compiler / "bin" / "pawncc",
                HERE / "check.pwn",
                *(f"-i{path}" for path in includes),
                f"-o{self.directory / 'gamemodes' / 'check.amx'}",
                "-;+",
                "-(+",
            ],
            env={**os.environ, "LD_LIBRARY_PATH": str(compiler / "lib")},
            capture_output=True,
            text=True,
        )
        check(result.returncode == 0, f"the game mode: {result.stdout}{result.stderr}")

    def open(self, node, required):
        settings = {
            "name": "Check",
            "announce": False,
            "network": {"port": self.port},
            "pawn": {"main_scripts": ["check 1"]},
            "crustline": {
                "node": f"127.0.0.1:{node.api_port}",
                "token": node.adapter_token,
                "required": required,
            },
        }
        (self.directory / "config.json").write_text(json.dumps(settings))
        self.start("omp-server")

    def says(self, text):
        return text in (self.directory.parent / "game" / "log.txt").read_text(errors="replace")

    def player_line(self, name):
        """What the game mode learned about a player."""
        text = (self.directory.parent / "game" / "log.txt").read_text(errors="replace")
        lines = re.findall(rf"check: {re.escape(name)} (signed_in=\d key=\w* small=\d)", text)
        return lines[-1] if lines else None


class Node(rehearse.Server):
    def create(self):
        super().create()
        self.adapter_token = self.run("crustd", "adapter", "add", "open-mp").strip()
        self.api_port, self.sign_in_port = free_port(), free_port()

    def serve(self, hub, game):
        address = f"127.0.0.1:{game.port}"
        self.start(
            "crustd", "run", "--hub", hub.address, "--query", address, "--game", "mp.open",
            "--address", address, "--listen", f"127.0.0.1:{self.sign_in_port}",
            "--local-api", f"127.0.0.1:{self.api_port}",
        )  # fmt: skip

    def ban(self, player, reason):
        """What the owner does in the panel."""
        link = re.search(r"http://\S+", self.run("crustd", "panel"))[0]
        panel, code = link.split("/#code=")
        session = post(f"{panel}/api/session", {"code": code})["session"]
        post(f"{panel}/api/bans", {"player": player, "reason": reason}, session)


def post(url, body, session=None):
    headers = {"Content-Type": "application/json"}
    if session:
        headers["Authorization"] = f"Bearer {session}"
    request = urllib.request.Request(url, json.dumps(body).encode(), headers)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(request, timeout=10) as answer:
        content = answer.read()
    return json.loads(content) if content else None


class Person(rehearse.Player):
    """A player with the client. The token that it gives to the game is used by
    a network client."""

    def play(self, node, hub, nickname):
        """Returns the token, or None if the node does not let the player in."""
        output = self.run(
            "crustline", "play", "--no-start", "--nickname", nickname, "--hub", hub.address,
            "--allow-network", "127.0.0.0/8", node.id, expect=None,
        )  # fmt: skip
        ticket = re.search(
            r"address   127\.0\.0\.1:(\d+)\nnickname  ([A-Z2-7]{20})$", output, re.MULTILINE
        )
        return ticket and ticket[2]


def refused(player, message):
    check(player.has_ended.wait(PATIENCE), f"{player.name_at_start} is removed")
    check(not player.is_in_game.is_set(), f"{player.name_at_start} does not enter")
    check(any(message in line for line in player.messages), f"{message!r}: {player.messages}")


def scenario(programs, base, downloads, component, machines):
    def machine(made):
        machines.append(made)
        return made

    tables = samp_client.Tables(download(RAKNET, downloads))
    game = machine(Game(base, downloads, component))
    hub = machine(Hub(programs, base, "hub"))
    node = machine(Node(programs, base, "node"))
    alice, bob = (machine(Person(programs, base, name)) for name in ("alice", "bob"))
    for one in (node, alice, bob):
        one.create()

    def enter(name):
        return samp_client.Player(tables, game.port, name)

    def is_in_game(player):
        return player.is_in_game.wait(PATIENCE)

    def names_seen(player):
        return {name for _, _, name in player.names if name}

    hub.serve()
    game.open(node, required=False)
    node.serve(hub, game)
    wait_for("the component finds the node", lambda: game.says("Connected to the Crustline node"))
    wait_for("the Hub lists the server", lambda: alice.sees(node, hub))

    guest = enter("Guest")
    check(is_in_game(guest), "a guest enters")
    token = alice.play(node, hub, "Alice")
    check(token, "Alice gets a token")
    player = enter(token)
    check(is_in_game(player), "Alice enters")
    wait_for("Alice learns her name", lambda: ("name", player.id, "Alice") in player.names)
    wait_for("the guest sees Alice", lambda: "Alice" in names_seen(guest))
    check(names_seen(guest) <= {"Guest", "Alice"}, f"nobody sees the token: {guest.names}")
    found = re.fullmatch(r"signed_in=1 key=(\w{64}) small=0", game.player_line("Alice") or "")
    check(found, f"the game mode knows who Alice is: {game.player_line('Alice')}")
    check(game.player_line("Guest") == "signed_in=0 key= small=0", "the guest has no key")
    key = found[1]
    yield "a player enters under a real nickname, and nobody sees the token"

    refused(enter(token), USED)
    refused(enter(NOBODY), USED)
    refused(enter(alice.play(node, hub, "Alice2")), ALREADY_HERE)
    player.leave()
    wait_for("Alice leaves", lambda: game.says("Alice has left"))
    again = enter(alice.play(node, hub, "Alice_New"))
    check(is_in_game(again), "Alice comes back")
    wait_for("the game mode", lambda: game.player_line("Alice_New"))
    check(key in game.player_line("Alice_New"), "the key stays the same under a new nickname")
    yield "a token works once, and the same person always has the same key"

    start = time.monotonic()
    node.ban(key, "Читы")
    check(again.has_ended.wait(PATIENCE), "a ban removes the player")
    seconds = time.monotonic() - start
    check("You are banned from this server: Читы" in again.messages, f"{again.messages}")
    check(alice.play(node, hub, "Alice") is None, "a banned player gets no token")
    check(not guest.has_ended.is_set(), "the guest stays")
    guest.leave()
    yield f"a ban in the panel removes the player from the game within {seconds * 1000:.0f} ms"

    player = enter(bob.play(node, hub, "Bob"))
    check(is_in_game(player), "Bob enters")
    wait_for("the game mode", lambda: game.player_line("Bob"))
    key = re.search(r"key=(\w+)", game.player_line("Bob"))[1]
    node.stop(abruptly=True)
    wait_for("the component notices", lambda: game.says("No connection to the Crustline node"))
    refused(enter(NOBODY), UNAVAILABLE)
    check(not player.has_ended.is_set(), "Bob keeps playing without the node")
    node.serve(hub, game)
    wait_for("the panel is back", lambda: "http" in node.run("crustd", "panel", expect=None))
    node.ban(key, "Later")
    check(player.has_ended.wait(PATIENCE), "a ban works after a restart of the node")
    yield "the game goes on while the node is stopped, and bans work again afterwards"

    game.stop()
    game.open(node, required=True)
    carol = machine(Person(programs, base, "carol"))
    carol.create()

    def carol_enters():
        ticket = carol.play(node, hub, "Carol")
        return ticket and is_in_game(enter(ticket))

    wait_for("Carol enters", carol_enters)
    refused(enter("Guest"), ONLY_CRUSTLINE)
    yield "with crustline.required, only players with Crustline enter"


def main():
    if len(sys.argv) not in (3, 4):
        sys.exit(__doc__)
    programs, component = (Path(argument).resolve() for argument in sys.argv[1:3])
    machines = []
    with tempfile.TemporaryDirectory() as directory:
        base = Path(directory)
        downloads = Path(sys.argv[3] if len(sys.argv) == 4 else base / "downloads").resolve()
        downloads.mkdir(parents=True, exist_ok=True)
        try:
            for result in scenario(programs, base, downloads, component, machines):
                print(f"passed: {result}", flush=True)
        except Failure as failure:
            for machine in machines:
                machine.log.flush()
                text = Path(machine.log.name).read_text(errors="replace")
                print(f"--- {Path(machine.log.name).parent.name}\n{text}", file=sys.stderr)
            sys.exit(f"FAILED: {failure}")
        finally:
            for machine in machines:
                machine.stop(abruptly=True)
                machine.log.close()


if __name__ == "__main__":
    main()
