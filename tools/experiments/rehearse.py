"""Runs the experiments of the proof of concept on one machine.

Every program is a separate process with its own directory, as if it ran on its
own machine. Usage, from the root of the repository:

    cargo build --workspace
    python3 tools/experiments/rehearse.py target/debug
"""

import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

NETWORK = "0011223344556677"
GAME = "org.example.game"
PATIENCE = 30


class Failure(Exception):
    pass


def check(condition, what):
    if not condition:
        raise Failure(what)


def wait_for(what, condition):
    """Returns how many seconds it took until the condition was true."""
    start = time.monotonic()
    while not condition():
        check(time.monotonic() - start < PATIENCE, f"timeout: {what}")
        time.sleep(0.05)
    return time.monotonic() - start


def free_port(address="127.0.0.1", kind=socket.SOCK_STREAM):
    """A port that is free for TCP can be taken for UDP, so ask for the right kind."""
    with socket.socket(type=kind) as probe:
        probe.bind((address, 0))
        return probe.getsockname()[1]


class Machine:
    """A directory with programs that see nothing outside it but the network."""

    def __init__(self, programs: Path, base: Path, name: str):
        self.programs = programs
        self.directory = base / name
        self.directory.mkdir()
        self.log = (self.directory / "log.txt").open("w")
        self.process = None

    def run(self, program, *args, stdin=None, expect=0):
        command = [str(self.programs / program), *map(str, args)]
        result = subprocess.run(
            command, cwd=self.directory, input=stdin, capture_output=True, text=True, timeout=60
        )
        if expect is not None:
            check(result.returncode == expect, f"{program} {args[0]}: {result.stderr}")
        return result.stdout

    def start(self, program, *args):
        command = [str(self.programs / program), *map(str, args)]
        self.process = subprocess.Popen(
            command, cwd=self.directory, stdout=self.log, stderr=self.log
        )

    def output(self):
        """What the programs have printed so far."""
        return (self.directory / "log.txt").read_text()

    def stop(self, abruptly=False):
        if self.process is None:
            return
        if abruptly:
            self.process.kill()
        else:
            self.process.terminate()
        self.process.wait(timeout=20)
        self.process = None


class Hub(Machine):
    def __init__(self, *place):
        super().__init__(*place)
        output = self.run("crustline-hub", "init", "--network", NETWORK)
        self.id = re.search(r"HubID: (\w{64})", output)[1]
        self.port = free_port()
        self.address = f"https://127.0.0.1:{self.port}#{self.id}"

    def serve(self, *neighbours):
        peers = [part for hub in neighbours for part in ("--peer", hub.address)]
        listen = f"127.0.0.1:{self.port}"
        self.start("crustline-hub", "--listen", listen, "--sync-interval", 1, *peers)

    def discover(self, *neighbours, games=()):
        """Like `serve`, but the Hub announces itself and finds others."""
        address = f"127.0.0.1:{self.port}"
        options = ["--public-address", address, "--allow-network", "127.0.0.0/8"]
        options += [part for hub in neighbours for part in ("--peer", hub.address)]
        options += [part for game in games for part in ("--game", game)]
        self.start("crustline-hub", "--listen", address, "--sync-interval", 1, *options)


class Server(Machine):
    """A game server with its node."""

    def create(self):
        output = self.run("crustd", "init", "--network", NETWORK)
        self.phrase = re.search(r"^(?:[a-z]+ ){23}[a-z]+$", output, re.MULTILINE)[0]
        self.id = self.server_id()

    def restore(self, phrase):
        self.run("crustd", "restore", "--network", NETWORK, stdin=phrase + "\n")
        self.id = self.server_id()

    def server_id(self):
        return re.search(r"\b\w{64}\b", self.run("crustd", "id"))[0]

    def announce(self, name, *hubs, options=()):
        port = free_port()
        chosen = [part for hub in hubs for part in ("--hub", hub.address)]
        self.start(
            "crustd", "run", *chosen, "--name", name, "--game", GAME,
            "--address", "127.0.0.1:27015", "--listen", f"127.0.0.1:{port}", *options,
        )  # fmt: skip


class Player(Machine):
    def create(self):
        self.run("crustline", "create-player", "--network", NETWORK)

    def sees(self, server, *hubs, options=()):
        chosen = [part for hub in hubs for part in ("--hub", hub.address)]
        output = self.run("crustline", "servers", "--network", NETWORK, *chosen, *options, expect=None)
        return server.id in output

    def join(self, server, *hubs):
        chosen = [part for hub in hubs for part in ("--hub", hub.address)]
        allowed = ("--allow-network", "127.0.0.0/8")
        return self.run("crustline", "join", *chosen, *allowed, server.id, expect=None)


def experiments(programs: Path, base: Path, machines: list):
    def machine(kind, name):
        machines.append(kind(programs, base, name))
        return machines[-1]

    a, b = machine(Hub, "hub-a"), machine(Hub, "hub-b")
    a.serve(b)
    b.serve(a)
    server, player = machine(Server, "server"), machine(Player, "player")
    server.create()
    player.create()
    server.announce("First", a, b)
    seconds = wait_for(
        "both Hubs list the server", lambda: all(player.sees(server, hub) for hub in (a, b))
    )
    yield "E1, E2", f"both Hubs list the server after {seconds:.1f} s"

    check("Welcome" in player.join(server, a, b), "the player signs in")
    yield "E3", "the player signs in with a key"

    before = server.id
    server.stop()
    check(server.server_id() == before, "the ServerID survives a restart")
    a.stop()
    b.stop()
    moved = machine(Server, "new-server")
    # The time in seconds orders the keys of a server. Two different keys of the
    # same second would look like a stolen phrase.
    time.sleep(1.1)
    moved.restore(server.phrase)
    check(moved.id == before, "the phrase alone gives the same ServerID")
    yield "E4", "same ServerID on a new machine from the phrase alone, all Hubs off"

    a.serve(b)
    b.serve(a)
    start = time.monotonic()
    moved.announce("First", a, b)
    wait_for("the player finds the new address", lambda: "Welcome" in player.join(moved, a, b))
    yield "E5", f"signed in at the new address {time.monotonic() - start:.1f} s after the move"

    b.stop()
    copy = base / "old-copy"
    shutil.copytree(b.directory, copy, ignore=shutil.ignore_patterns("*.state"))
    b.serve(a)
    second = machine(Server, "second-server")
    second.create()
    second.announce("Second", a)
    seconds = wait_for("the server spreads to B", lambda: player.sees(second, b))
    yield "E6", f"a server published only at Hub A is listed by Hub B after {seconds:.1f} s"

    b.stop(abruptly=True)
    for file in b.directory.glob("hub.db*"):
        if file.suffix != ".state":
            file.unlink()
    for file in copy.glob("hub.db*"):
        shutil.copy(file, b.directory)
    b.serve(a)
    seconds = wait_for("the restored Hub catches up", lambda: player.sees(second, b))
    third = machine(Server, "third-server")
    third.create()
    third.announce("Third", b)
    wait_for("Hub A reads the restored Hub", lambda: player.sees(third, a))
    yield (
        "E6",
        f"Hub B is complete {seconds:.1f} s after an old copy was restored, and A follows it",
    )

    a.stop(abruptly=True)
    check(all(player.sees(one, b) for one in (moved, second, third)), "Hub B lists all servers")
    yield "E9", "Hub A is switched off, and Hub B still lists every server"

    b.stop()
    check("Welcome" in player.join(moved), "the saved address works without any Hub")
    b.serve(a)
    fourth, newcomer = machine(Server, "fourth-server"), machine(Player, "second-player")
    fourth.create()
    newcomer.create()
    fourth.announce("Fourth", b)
    wait_for("a new player joins a new server", lambda: "Welcome" in newcomer.join(fourth, b))
    yield "E10", "saved address without Hubs, and a new server and a new player with Hub B alone"

    first, second_hub = machine(Hub, "first-hub"), machine(Hub, "second-hub")
    partial = machine(Hub, "partial-hub")
    first.discover()
    second_hub.discover(first)
    partial.discover(first, games=[GAME])
    synchronizing = f"synchronizing with {second_hub.address}"
    seconds = wait_for("the Hubs find each other", lambda: synchronizing in partial.output())
    first.stop(abruptly=True)
    fifth = machine(Server, "fifth-server")
    fifth.create()
    fifth.announce("Fifth", second_hub)
    wait_for("the server spreads without the first Hub", lambda: player.sees(fifth, partial))
    partial.stop()
    for file in partial.directory.glob("hub.db*"):
        if file.suffix != ".state":
            file.unlink()
    partial.discover(second_hub, games=[GAME])
    wait_for("the Hub for one game recovers", lambda: player.sees(fifth, partial))
    yield (
        "V2",
        f"two Hubs that knew only a third one found each other after {seconds:.1f} s, and the one"
        " for a single game recovered after it lost its database",
    )

    allowed = ("--allow-network", "127.0.0.0/8")
    sixth, wanderer = machine(Server, "sixth-server"), machine(Player, "third-player")
    sixth.create()
    sixth.announce("Sixth", second_hub, options=allowed)
    announced = f"{partial.address.split('#')[0]}: announced"
    wait_for("the server finds the other Hub", lambda: announced in sixth.output())
    check(wanderer.sees(sixth, second_hub, options=allowed), "the player knows one Hub")
    second_hub.stop(abruptly=True)
    check(wanderer.sees(sixth, options=allowed), "the player does not need the first Hub any more")
    yield (
        "V2",
        "a server and a player that knew only one Hub found the other, and the player still sees"
        " the server after the first one is gone",
    )


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    programs = Path(sys.argv[1]).resolve()
    machines = []
    with tempfile.TemporaryDirectory() as base:
        try:
            for name, result in experiments(programs, Path(base), machines):
                print(f"{name:7} passed: {result}", flush=True)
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
