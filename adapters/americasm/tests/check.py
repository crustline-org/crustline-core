"""Lets players into a real AmericasM server, by its own way and by the door of
a Crustline node, and bans them at either side.

    cargo build -p crustline-node -p crustline-hub -p crustline-client
    python3 adapters/americasm/tests/check.py target/debug AMERICASM

AMERICASM is the directory of an unpacked AmericasM release for this system. The
players are the clients without a game of its own `americasm-cli`. Everything
else is what an owner and a player would run.
"""

import json
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.append(str(HERE.parents[2] / "tools" / "experiments"))

import rehearse
from rehearse import Failure, Hub, Machine, check, free_port

BANNED = "You are banned from this server: Cheating"
TIMEOUT = 45


def wait_for(what, condition, patience=rehearse.PATIENCE):
    end = time.monotonic() + patience
    while not condition():
        check(time.monotonic() < end, f"timeout: {what}")
        time.sleep(0.05)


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
    """One of the programs of AmericasM."""

    def start(self, program, *args):
        self.process = subprocess.Popen(
            [str(self.programs / program), *map(str, args)],
            cwd=self.directory,
            stdin=subprocess.PIPE,
            stdout=self.log,
            stderr=self.log,
            text=True,
        )

    def output(self):
        return re.sub(r"\x1b\[[0-9;]*m", "", super().output())


class Game(Program):
    def open(self, node):
        self.port = free_port()
        resources = self.directory / "resources"
        shutil.copytree(HERE.parent / "crustline", resources / "crustline", dirs_exist_ok=True)
        settings = f"""
[server]
bind = "127.0.0.1:{self.port}"
asset_http_bind = "off"

[visibility]
visibility = "private"
join_code = false
update_check = false

[resources]
resources_dir = "resources"
enabled_resources = ["crustline"]

[security]
script_player_ips = true
allow_loopback_admin = false

[capabilities]
allow_http_resources = ["crustline"]
private_backend_hosts = ["127.0.0.1:{node.api_port}"]

[convars]
crustline_node = "http://127.0.0.1:{node.api_port}"
crustline_token = "{node.adapter_token}"
"""
        (self.directory / "server.toml").write_text(settings)
        self.start("americasm-server", "--non-interactive", "--web-panel-bind", "off")

    def type(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    def joined(self):
        """Number, key and address of everybody who has come in, in order."""
        return re.findall(r"player joined .*player_id=(\d+) .*identity=(cta:\w+) src=([\d.]+):", self.output())

    def left(self):
        return dict(re.findall(r'player left client_id=(\d+) .*reason="([^"]*)"', self.output()))


class Node(rehearse.Server):
    def create(self):
        super().create()
        added = self.run("crustd", "adapter", "add", "americasm", "--allow", "status,auth,bans")
        self.adapter_token = added.strip()
        self.api_port, self.sign_in_port, self.door_port = (free_port() for _ in range(3))

    def serve(self, hub, game_port):
        self.start(
            "crustd", "run", "--hub", hub.address, "--name", "Check", "--game", "tech.americasm",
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


class Switch:
    """Leads one client to the door first, and to another way in later. The
    simulated players get a new key at each start, so the same one has to go on."""

    def __init__(self, port):
        self.to = port
        self.front = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.front.bind(("127.0.0.1", 0))
        self.port = self.front.getsockname()[1]
        self.backs = {}
        threading.Thread(target=self.take, daemon=True).start()

    def take(self):
        while True:
            packet, client = self.front.recvfrom(2048)
            way = (client, self.to)
            if way not in self.backs:
                back = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                back.connect(("127.0.0.1", self.to))
                self.backs[way] = back
                threading.Thread(target=self.bring, args=(back, client), daemon=True).start()
            try:
                self.backs[way].send(packet)
            except OSError:
                pass

    def bring(self, back, client):
        while True:
            try:
                self.front.sendto(back.recv(2048), client)
            except OSError:
                time.sleep(0.01)


def scenario(programs, release, base, machines):
    def machine(made):
        machines.append(made)
        return made

    game = machine(Game(release, base, "game"))
    hub = machine(Hub(programs, base, "hub"))
    node = machine(Node(programs, base, "node"))
    alice, bob = (machine(Person(programs, base, name)) for name in ("alice", "bob"))
    for one in (node, alice, bob):
        one.create()

    def guest(name, seconds):
        made = machine(Program(release, base, name))
        address = f"127.0.0.1:{game.port}"
        made.start("americasm-cli", "stress", "--addr", address, "--clients", 1, "--duration", seconds, "--json")
        return made

    def play(person, name):
        """Joins through the door. About 25 seconds later the simulated player
        leaves and comes back with the same key, also after a ban."""
        before = len(game.joined())
        switch = Switch(person.enter(node, hub))
        made = machine(Program(release, base, f"{name}-game"))
        address = f"127.0.0.1:{switch.port}"
        made.start(
            "americasm-cli", "swarm", "--addr", address, "--players", 1, "--net", "lan",
            "--duration", 30, "--chaos", "--churn", 0,
        )  # fmt: skip
        wait_for(f"{name} enters", lambda: len(game.joined()) > before)
        number, key, address = game.joined()[-1]
        check(address != "127.0.0.1", f"{name} has an address of their own")
        return switch, made, number, key

    hub.serve()
    game.open(node)
    node.serve(hub, game.port)
    connected = "connected to the Crustline node"
    wait_for("the script finds the node", lambda: connected in game.output())
    wait_for("the Hub lists the server", lambda: alice.sees(node, hub))
    yield "the script finds the node, and the server is in the list"

    guest("guest", 20)
    wait_for("the guest enters", lambda: len(game.joined()) == 1)
    guest_number = game.joined()[0][0]
    way, alices_game, number, _ = play(alice, "alice")
    (alices_key,) = node.at_door()
    bobs_way, _, bobs_number, bob_in_game = play(bob, "bob")
    (bobs_key,) = set(node.at_door()) - {alices_key}
    yield "two players enter through the door, and somebody else by AmericasM's own way"

    # The script looks every two seconds whose the addresses are.
    time.sleep(3)
    game.type(f"crustban {guest_number}")
    wait_for("an answer", lambda: "has never come through the door" in game.output())
    game.type(f"crustban #{number} 30m Cheating")
    wait_for("the node has the ban", lambda: alices_key in node.bans())
    ban = node.bans()[alices_key]
    check(ban["reason"] == "Cheating" and ban["expires"], f"with reason and end: {ban}")
    wait_for("Alice is removed", lambda: game.left().get(number) == BANNED)
    check(alice.enter(node, hub) is None, "Alice cannot sign in again")
    yield "crustban in the game bans at the node"

    node.api("POST", "bans/add", {"player": bobs_key, "reason": "Cheating"})
    wait_for("Bob is removed", lambda: game.left().get(bobs_number) == BANNED)
    check(guest_number not in game.left(), "the guest stays")
    node.api("POST", "bans/lift", {"player": bobs_key})
    # The script asks every two seconds.
    time.sleep(3)
    yield "a ban at the node removes a player from the game"

    node.stop(abruptly=True)
    game.stop(abruptly=True)
    before = len(game.joined())
    game.open(node)
    wait_for("the script notices", lambda: "no bans from the Crustline node" in game.output())
    way.to = bobs_way.to = game.port
    refused = f'"join_fail_reasons":{{"{BANNED}"'
    wait_for("Alice is refused", lambda: refused in alices_game.output(), TIMEOUT)
    check(bob_in_game in [one[1] for one in game.joined()[before:]], "Bob is back")
    yield "at AmericasM's own way, a ban holds without the node, and a lifted one is lifted"

    node.serve(hub, game.port)
    wait_for("the script finds the node", lambda: game.output().count(connected) == 2)
    guest("another-guest", 90)
    # The node announces changes at most once in a minute.
    wait_for("the number of players", lambda: "players  1/64" in alice.list_of(hub), 90)
    yield "the list shows how many people play"


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    programs, release = (Path(argument).resolve() for argument in sys.argv[1:])
    machines = []
    with tempfile.TemporaryDirectory() as directory:
        try:
            for result in scenario(programs, release, Path(directory), machines):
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
