"""Asks a real ReVIvedMP server for its status, and goes to it by the door of a
Crustline node.

    cargo build -p crustline-node -p crustline-hub -p crustline-client
    python3 adapters/revivedmp/tests/check.py target/debug REVIVEDMP

REVIVEDMP is the directory of an unpacked server of ReVIvedMP. There is no script
of ours for it, only what the node knows of the server. The releases have no
simulated players, so nobody plays here: what goes through the door is the
question for the status.
"""

import json
import re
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
from rehearse import Failure, Hub, Machine, check, free_port, wait_for

GAME = "mp.revive"
QUESTION = b"RVQ1\0\0\0\x01"
ANSWER = b"RVI1\0\0\0\x01"


class Game(Machine):
    def open(self):
        self.port = free_port(kind=socket.SOCK_DGRAM)
        settings = f'port = {self.port}\nbind = "127.0.0.1"\nmax_players = 7\n'
        (self.directory / "revived-server.toml").write_text(settings)
        self.start("revived-server", "--config", "revived-server.toml")


class Node(rehearse.Server):
    def create(self):
        super().create()
        added = self.run("crustd", "adapter", "add", "check", "--allow", "bans")
        self.adapter_token = added.strip()
        self.api_port, self.sign_in_port = free_port(), free_port()
        self.door_port = free_port(kind=socket.SOCK_DGRAM)

    def serve(self, hub, game_port):
        self.start(
            "crustd", "run", "--hub", hub.address, "--query", f"127.0.0.1:{game_port}", "--game", GAME,
            "--address", f"127.0.0.1:{game_port}", "--listen", f"127.0.0.1:{self.sign_in_port}",
            "--door", f"127.0.0.1:{self.door_port}", "--local-api", f"127.0.0.1:{self.api_port}",
        )  # fmt: skip

    def api(self, method, what, body=None):
        headers = {"Content-Type": "application/json", "Authorization": f"Bearer {self.adapter_token}"}
        data = None if body is None else json.dumps(body).encode()
        url = f"http://127.0.0.1:{self.api_port}/local/v1/{what}"
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(urllib.request.Request(url, data, headers, method=method), timeout=10) as answer:
            return json.loads(answer.read())


class Person(rehearse.Player):
    def list_of(self, hub):
        network = ("--network", rehearse.NETWORK, "--hub", hub.address)
        return self.run("crustline", "servers", *network, expect=None) or ""

    def enter(self, node, hub):
        """Signs in, and keeps the way through the door open."""
        before = len(self.output())
        self.start(
            "crustline", "join", "--door", "--hub", hub.address,
            "--allow-network", "127.0.0.0/8", node.id,
        )  # fmt: skip
        news = lambda: self.output()[before:]
        wait_for("the way in", lambda: "address for the game" in news() or self.process.poll())
        address = re.search(r"address for the game: \S+:(\d+)", news())
        return int(address[1]) if address else None


def answers(port):
    """Whether the server answers there. A packet can get lost."""
    with socket.socket(type=socket.SOCK_DGRAM) as game:
        game.settimeout(1)
        for _ in range(3):
            try:
                game.sendto(QUESTION, ("127.0.0.1", port))
                if game.recv(2048).startswith(ANSWER):
                    return True
            except OSError:
                time.sleep(0.2)
    return False


def scenario(programs, release, base, machines):
    def machine(made):
        machines.append(made)
        return made

    game = machine(Game(release, base, "game"))
    hub = machine(Hub(programs, base, "hub"))
    node = machine(Node(programs, base, "node"))
    alice = machine(Person(programs, base, "alice"))
    node.create()
    alice.create()

    hub.serve()
    game.open()
    wait_for("the server answers", lambda: answers(game.port))
    node.serve(hub, game.port)
    wait_for("the node understands the answer", lambda: "the game answers: " in node.output())
    wait_for("the Hub lists the server", lambda: re.search(r"players\s+0/7\b", alice.list_of(hub)))
    yield "the node reads the status, and the server is in the list"

    port = alice.enter(node, hub)
    check(port, "Alice can sign in")
    check(answers(port), "the server answers through the door")
    (alices_key,) = [one["player"] for one in node.api("GET", "door/players")["players"]]
    yield "a player reaches the server through the door"

    node.api("POST", "bans/add", {"player": alices_key, "reason": "Cheating"})
    check(not answers(port), "the door is closed for Alice")
    alice.stop(abruptly=True)
    check(alice.enter(node, hub) is None, "Alice cannot sign in again")
    yield "a ban at the node closes the door"


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    programs, release = (Path(argument).resolve() for argument in sys.argv[1:])
    machines = []
    with tempfile.TemporaryDirectory() as directory:
        try:
            for result in scenario(programs, release, Path(directory), machines):
                print(f"passed: {result}", flush=True)
        except (Failure, subprocess.SubprocessError) as failure:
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
