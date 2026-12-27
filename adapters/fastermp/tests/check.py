"""Lets players into a real FasterMP server, by its own way and by the door of
a Crustline node, and bans them at either side.

    cargo build -p crustline-node -p crustline-hub -p crustline-client
    python3 adapters/fastermp/tests/check.py target/debug SIXM_SERVER [ARGUMENT...]

SIXM_SERVER is `sixm-server` of a FasterMP release, or a program that starts it,
such as a script with Wine. The players are its own `bot`, a client without a
game. Everything else is what an owner and a player would run.
"""

import json
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.append(str(HERE.parents[2] / "tools" / "experiments"))

import rehearse
from rehearse import Failure, Hub, Machine, check, free_port, wait_for

BANNED = "You are banned from this server: Cheating"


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
    """`sixm-server`, as a server or as a bot."""

    def __init__(self, command, base, name):
        super().__init__(base, base, name)
        self.command = command

    def start(self, *args):
        self.process = subprocess.Popen(
            [*self.command, *map(str, args)],
            cwd=self.directory,
            stdin=subprocess.PIPE,
            stdout=self.log,
            stderr=self.log,
            text=True,
        )

    def has_ended(self):
        return self.process.poll() is not None


class Game(Program):
    def open(self, node):
        self.port = free_port()
        resources = self.directory / "resources"
        shutil.copytree(HERE.parent / "crustline", resources / "crustline", dirs_exist_ok=True)
        settings = f"""
who = "home"
open_port = false
bind = "127.0.0.1:{self.port}"

[convars]
crustline_node = "http://127.0.0.1:{node.api_port}"
crustline_token = "{node.adapter_token}"
crustline_max_players = 32

[network.resources]
crustline = ["127.0.0.1:{node.api_port}"]
"""
        (self.directory / "server.toml").write_text(settings)
        self.start()

    def type(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    def number_of(self, name):
        found = re.findall(rf"#(\d+) {name} \(", self.output())
        return found[-1] if found else None

    def has(self, name):
        """Whether somebody with this name is in the game now."""
        before = len(re.findall(r"\d+ players: ", self.output()))
        self.type("players")
        lines = lambda: re.findall(r"\d+ players: (.*)", self.output())
        wait_for("the list of players", lambda: len(lines()) > before)
        return f" {name} (" in f" {lines()[-1]}"


class Node(rehearse.Server):
    def create(self):
        super().create()
        added = self.run("crustd", "adapter", "add", "fastermp", "--allow", "status,auth,bans")
        self.adapter_token = added.strip()
        self.api_port, self.sign_in_port, self.door_port = (free_port() for _ in range(3))

    def serve(self, hub, game_port):
        self.start(
            "crustd", "run", "--hub", hub.address, "--name", "Check", "--game", "app.fastermp",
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
        address = re.search(r"address for the game: (\S+)", news())
        code = re.search(r"token for the game, valid once: (\w{20})", news())
        return (address[1], code[1]) if address and code else None


def scenario(programs, command, base, machines):
    def machine(made):
        machines.append(made)
        return made

    game = machine(Game(command, base, "game"))
    hub = machine(Hub(programs, base, "hub"))
    node = machine(Node(programs, base, "node"))
    alice = machine(Person(programs, base, "alice"))
    node.create()
    alice.create()
    bots = 0

    def bot(name, address, *args):
        """Everybody keeps their FasterMP key in a file."""
        nonlocal bots
        bots += 1
        made = machine(Program(command, base, f"{name}-{bots}"))
        made.start("bot", address, "--name", name, "--key", f"../{name}.key", "--stand", *args)
        return made

    def refused(name):
        made = bot(name, own_way)
        wait_for(f"{name} is refused", lambda: BANNED in made.output())
        check(not game.has(name), f"{name} is not in the game")
        made.stop(abruptly=True)

    hub.serve()
    game.open(node)
    own_way = f"127.0.0.1:{game.port}"
    node.serve(hub, game.port)
    connected = "connected to the Crustline node"
    wait_for("the script finds the node", lambda: connected in game.output())
    wait_for("the Hub lists the server", lambda: alice.sees(node, hub))
    yield "the script finds the node, and the server is in the list"

    guest = bot("Guest", own_way)
    wait_for("the guest enters", lambda: game.has("Guest"))
    way, code = alice.enter(node, hub)
    event = ("--event", "crustline:code", "--args", json.dumps([code]))
    player = bot("Alice", way, *event)
    wait_for("Alice enters", lambda: game.has("Alice"))
    (key,) = node.at_door()
    yield "a player enters through the door, and somebody else by FasterMP's own way"

    stolen = bot("Mallory", own_way, *event)
    wait_for("Mallory is told no", lambda: "Crustline did not take the code" in stolen.output())
    node.api("POST", "bans/add", {"player": key, "reason": "Cheating"})
    wait_for("Alice is removed", lambda: not game.has("Alice"))
    check(game.has("Guest") and game.has("Mallory"), "the others stay")
    check(node.at_door() == [], "the door is closed for Alice")
    check(alice.enter(node, hub) is None, "Alice cannot sign in again")
    player.stop(abruptly=True)
    refused("Alice")
    yield "a ban at the node also holds at FasterMP's own way, and a used code links nobody"

    node.stop(abruptly=True)
    wait_for("the script notices", lambda: "no bans from the Crustline node" in game.output())
    check(game.has("Guest"), "the game goes on without the node")
    game.stop(abruptly=True)
    for one in (guest, stolen):
        one.stop(abruptly=True)
    game.open(node)
    own_way = f"127.0.0.1:{game.port}"
    guest = bot("Guest", own_way)
    wait_for("the guest enters", lambda: game.has("Guest"))
    refused("Alice")
    yield "the ban holds when the game starts without the node"

    node.serve(hub, game.port)
    wait_for("the script finds the node", lambda: game.output().count(connected) == 2)
    node.api("POST", "bans/lift", {"player": key})
    # The script asks every two seconds.
    wait_for("Alice may enter", lambda: retry(bot, game, own_way))
    yield "a lifted ban is lifted at both ways"

    game.type(f"crustban #{game.number_of('Alice')} 30m Cheating")
    wait_for("the node has the ban", lambda: key in node.bans())
    ban = node.bans()[key]
    check(ban["reason"] == "Cheating" and ban["expires"], f"with reason and end: {ban}")
    wait_for("Alice is removed", lambda: not game.has("Alice"))
    refused("Alice")
    game.type(f"crustban #{game.number_of('Guest')}")
    wait_for("an answer", lambda: "has not shown a Crustline key" in game.output())
    yield "/crustban in the game bans at both ways"

    # The node announces changes at most once in a minute.
    end = time.monotonic() + 90
    while "players  1/32" not in alice.list_of(hub):
        check(time.monotonic() < end, "the list shows how many people play")
        time.sleep(2)
    yield "the list shows how many people play"


def retry(bot, game, own_way):
    made = bot("Alice", own_way)
    wait_for("an answer", lambda: BANNED in made.output() or game.has("Alice"))
    if game.has("Alice"):
        return True
    made.stop(abruptly=True)
    return False


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    programs = Path(sys.argv[1]).resolve()
    command = [str(Path(sys.argv[2]).resolve()), *sys.argv[3:]]
    machines = []
    with tempfile.TemporaryDirectory() as directory:
        try:
            for result in scenario(programs, command, Path(directory), machines):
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
