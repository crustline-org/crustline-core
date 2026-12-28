"""Lets players into a real VI:MP server, by its own way and by the door of
a Crustline node, and bans them at either side.

    cargo build -p crustline-node -p crustline-hub -p crustline-client
    python3 adapters/vi-mp/tests/check.py target/debug SERVER BOT

SERVER is the directory of an unpacked release `VI-MP-server-...` for this system.
The players are clients without a game: BOT is the program `vimp-bot` from the same
version of VI:MP. Everything else is what an owner and a player would run.
"""

import json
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
from rehearse import Failure, Hub, Machine, check, free_port

BANNED = "You are banned from this server: Cheating"


def wait_for(what, condition, patience=rehearse.PATIENCE):
    end = time.monotonic() + patience
    while not condition():
        check(time.monotonic() < end, f"timeout: {what}")
        time.sleep(0.05)


def free_game_port():
    """VI:MP takes the same port for UDP and TCP."""
    while True:
        port = free_port(kind=socket.SOCK_DGRAM)
        with socket.socket() as probe:
            try:
                probe.bind(("127.0.0.1", port))
            except OSError:
                continue
        return port


def request(method, url, body=None, token=None):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    data = None if body is None else json.dumps(body).encode()
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(urllib.request.Request(url, data, headers, method=method), timeout=10) as answer:
        content = answer.read()
    return json.loads(content) if content else None


class Program(Machine):
    """One of the programs of VI:MP."""

    def start(self, program, *args):
        self.process = subprocess.Popen(
            [str(program), *map(str, args)],
            cwd=self.directory,
            stdin=subprocess.PIPE,
            stdout=self.log,
            stderr=self.log,
            text=True,
        )


class Game(Program):
    def open(self, node):
        self.port = free_game_port()
        resources = self.directory / "resources"
        shutil.copytree(HERE.parent / "crustline", resources / "crustline", dirs_exist_ok=True)
        settings = f"""
endpoint_add_udp "127.0.0.1:{self.port}"
endpoint_add_tcp "127.0.0.1:{self.port}"
set sv_hostname "Check"
sv_maxclients 16
set crustline_node "http://127.0.0.1:{node.api_port}"
set crustline_token "{node.adapter_token}"
ensure crustline
"""
        (self.directory / "server.cfg").write_text(settings)
        self.start(self.programs / "vimp-server", "--cfg", "server.cfg")

    def type(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    def joined(self, name):
        """Number and address at each time that this player has come in."""
        return re.findall(rf"join: {name} \(id (\d+)\) from ([\d.]+):", self.output())

    def has_removed(self, name):
        return re.search(rf"leave: {name} \(id \d+\): dropped: {re.escape(BANNED)}", self.output())

    def has_refused(self, name):
        return re.search(rf"refused.*{name}.*{re.escape(BANNED)}", self.output())


class Node(rehearse.Server):
    def create(self):
        super().create()
        added = self.run("crustd", "adapter", "add", "vi-mp", "--allow", "status,auth,bans")
        self.adapter_token = added.strip()
        self.api_port, self.sign_in_port = free_port(), free_port()
        self.door_port = free_port(kind=socket.SOCK_DGRAM)

    def serve(self, hub, game_port):
        self.start(
            "crustd", "run", "--hub", hub.address, "--query", f"127.0.0.1:{game_port}", "--game", "app.vimp",
            "--address", f"127.0.0.1:{game_port}", "--listen", f"127.0.0.1:{self.sign_in_port}",
            "--door", f"127.0.0.1:{self.door_port}", "--local-api", f"127.0.0.1:{self.api_port}",
        )  # fmt: skip

    def api(self, method, what, body=None):
        url = f"http://127.0.0.1:{self.api_port}/local/v1/{what}"
        return request(method, url, body, self.adapter_token)

    def at_door(self):
        return [one["player"] for one in self.api("GET", "door/players")["players"]]

    def bans(self):
        return {ban["player"]: ban for ban in self.api("GET", "bans")["bans"]}


class Person(rehearse.Player):
    """Signs in, and keeps the way through the door open."""

    def list_of(self, hub):
        network = ("--network", rehearse.NETWORK, "--hub", hub.address)
        return self.run("crustline", "servers", *network, expect=None)

    def enter(self, node, hub):
        before = len(self.output())
        self.start(
            "crustline", "join", "--door", "--hub", hub.address,
            "--allow-network", "127.0.0.0/8", node.id,
        )  # fmt: skip
        news = lambda: self.output()[before:]
        wait_for("the way in", lambda: "address for the game" in news() or self.process.poll())
        address = re.search(r"address for the game: \S+:(\d+)", news())
        return int(address[1]) if address else None


def scenario(programs, release, bot, base, machines):
    def machine(made):
        machines.append(made)
        return made

    game = machine(Game(release, base, "game"))
    hub = machine(Hub(programs, base, "hub"))
    node = machine(Node(programs, base, "node"))
    alice, bob = (machine(Person(programs, base, name)) for name in ("alice", "bob"))
    for one in (node, alice, bob):
        one.create()

    def play(name, port, seconds=300):
        """The key of a simulated player belongs to the name."""
        made = machine(Program(release, base, f"{name}-game-{len(machines)}"))
        made.start(bot, "--server", f"127.0.0.1:{port}", "--names", name, "--count", 1, "--seconds", seconds)
        return made

    def come(name, port):
        before = len(game.joined(name))
        made = play(name, port)
        wait_for(f"{name} enters", lambda: len(game.joined(name)) > before)
        return made, *game.joined(name)[-1]

    hub.serve()
    game.open(node)
    node.serve(hub, game.port)
    connected = "connected to the Crustline node"
    wait_for("the script finds the node", lambda: connected in game.output())
    wait_for("the Hub lists the server", lambda: "Check" in (alice.list_of(hub) or ""))
    yield "the script finds the node, and the server is in the list"

    _, guest_number, _ = come("Guest", game.port)
    alices_game, number, address = come("Alice", alice.enter(node, hub))
    check(address not in ("127.0.0.1", ""), "Alice has an address of her own")
    (alices_key,) = node.at_door()
    bobs_game, _, bobs_address = come("Bob", bob.enter(node, hub))
    check(bobs_address not in ("127.0.0.1", address), "Bob has another one")
    (bobs_key,) = set(node.at_door()) - {alices_key}
    yield "two players enter through the door, and somebody else by VI:MP's own way"

    # The script looks every two seconds whose the addresses are.
    time.sleep(3)
    game.type(f"crustban {guest_number}")
    wait_for("an answer", lambda: "has never come through the door" in game.output())
    game.type(f"crustban #{number} 30m Cheating")
    wait_for("the node has the ban", lambda: alices_key in node.bans())
    ban = node.bans()[alices_key]
    check(ban["reason"] == "Cheating" and ban["expires"], f"with reason and end: {ban}")
    wait_for("Alice is removed", lambda: game.has_removed("Alice"))
    check(alice.enter(node, hub) is None, "Alice cannot sign in again")
    yield "crustban in the game bans at the node"

    node.api("POST", "bans/add", {"player": bobs_key, "reason": "Cheating"})
    wait_for("Bob is removed", lambda: game.has_removed("Bob"))
    check(not game.has_removed("Guest"), "the guest stays")
    node.api("POST", "bans/lift", {"player": bobs_key})
    # The script asks every two seconds.
    time.sleep(3)
    yield "a ban at the node removes a player from the game"

    alices_game.stop(abruptly=True)
    bobs_game.stop(abruptly=True)
    node.stop(abruptly=True)
    game.stop(abruptly=True)
    game.open(node)
    wait_for("the script notices", lambda: "no bans from the Crustline node" in game.output())
    before = len(game.joined("Alice"))
    play("Alice", game.port)
    wait_for("Alice is refused", lambda: game.has_refused("Alice"))
    come("Bob", game.port)
    check(len(game.joined("Alice")) == before, "Alice stays out")
    yield "at VI:MP's own way, a ban holds without the node, and a lifted one is lifted"

    node.serve(hub, game.port)
    wait_for("the script finds the node", lambda: game.output().count(connected) == 2)
    # The node announces changes at most once in a minute.
    wait_for("the number of players", lambda: "players  1/16" in alice.list_of(hub), 90)
    yield "the list shows how many people play"


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    programs, release, bot = (Path(argument).resolve() for argument in sys.argv[1:])
    machines = []
    with tempfile.TemporaryDirectory() as directory:
        try:
            for result in scenario(programs, release, bot, Path(directory), machines):
                print(f"passed: {result}", flush=True)
        except Failure as failure:
            for machine in machines:
                machine.log.flush()
                print(f"--- {machine.directory.name}\n{machine.output()}", file=sys.stderr)
            sys.exit(f"FAILED: {failure}")
        finally:
            for machine in machines:
                machine.stop(abruptly=True)
                machine.log.close()


if __name__ == "__main__":
    main()
