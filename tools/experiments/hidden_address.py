"""Checks that nobody learns the address of a protected server.

Three machines are simulated with network namespaces: the server, one with two
relays, and
the public side with a Hub and a player. The server could reach the public side
directly, so every attempt would be seen. All packets are captured. Needs Linux,
root, iproute2 and tcpdump. Usage, from the root of the repository:

    cargo build --workspace
    sudo python3 tools/experiments/hidden_address.py target/debug
"""

import re
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from rehearse import GAME, NETWORK, Failure, Machine, check, wait_for

SERVER, TO_SERVER = "10.9.1.2", "10.9.1.1"
PUBLIC, TO_PUBLIC = "10.9.2.2", "10.9.2.1"
SPACES = {name: f"crust-{name}" for name in ("server", "relay", "public")}
TUNNEL_PORTS = (7445, 7446)
SECRET = SERVER.encode()

GAME_SERVER = """
import socket
game = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
game.bind(("127.0.0.1", 27015))
while True:
    packet, player = game.recvfrom(2000)
    game.sendto(b"answer to " + packet, player)
"""

GAME_CLIENT = f"""
import socket, sys
player = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
player.settimeout(5)
player.sendto(b"hello", ("{TO_PUBLIC}", int(sys.argv[1])))
print(player.recvfrom(2000))
"""

KNOCK = """
import socket, sys
try:
    socket.create_connection((sys.argv[1], int(sys.argv[2])), 2)
    print("open")
except OSError:
    print("closed")
"""


def ip(*args):
    subprocess.run(["ip", *args], check=True, capture_output=True)


class Place(Machine):
    """A machine in one of the namespaces."""

    space = "public"

    def run(self, program, *args, stdin=None, expect=0):
        inside = ["netns", "exec", SPACES[self.space], self.path(program), *map(str, args)]
        result = subprocess.run(
            ["ip", *inside], cwd=self.directory, input=stdin, capture_output=True, text=True, timeout=60
        )
        if expect is not None:
            check(result.returncode == expect, f"{program} {args[:1]}: {result.stderr}")
        return result.stdout

    def start(self, program, *args):
        # `ip` replaces itself with the program, so signals reach it.
        command = ["ip", "netns", "exec", SPACES[self.space], self.path(program), *map(str, args)]
        self.process = subprocess.Popen(
            command, cwd=self.directory, stdout=self.log, stderr=self.log
        )

    def path(self, program):
        own = self.programs / program
        return str(own) if own.exists() else program


class Hub(Place):
    def serve(self):
        output = self.run("crustline-hub", "init", "--network", NETWORK)
        self.id = re.search(r"HubID: (\w{64})", output)[1]
        self.address = f"https://{PUBLIC}:8443#{self.id}"
        self.start("crustline-hub", "--listen", f"{PUBLIC}:8443")


class Relay(Place):
    space = "relay"

    def serve(self, server, tunnel_port, ports):
        self.address = f"{TO_PUBLIC}:{tunnel_port}"
        self.start(
            "crustline-relay", "--listen", f"0.0.0.0:{tunnel_port}", "--ports", ports,
            "--server", server.id, "--allow-network", "10.9.0.0/16",
        )  # fmt: skip
        wait_for("the relay starts", lambda: "RelayID" in self.output())
        self.id = re.search(r"RelayID: (\w{64})", self.output())[1]


class Server(Place):
    space = "server"

    def create(self):
        self.run("crustd", "init", "--network", NETWORK)
        self.id = re.search(r"\b\w{64}\b", self.run("crustd", "id"))[0]

    def announce(self, hub, relays=()):
        way = ["--address", f"{SERVER}:27015"]
        if relays:
            way = ["--address", "127.0.0.1:27015"]
        for relay in relays:
            way += ["--relay", f"{relay.address}#{relay.id}"]
        self.start("crustd", "run", "--hub", hub.address, "--name", "Test", "--game", GAME, *way)


class Player(Place):
    def sees(self, server, hub):
        options = ("--network", NETWORK, "--hub", hub.address, "--allow-network", "10.9.0.0/16")
        return server.id in self.run("crustline", "servers", *options, expect=None)

    def join(self, server, hub):
        options = ("--hub", hub.address, "--allow-network", "10.9.0.0/16")
        return "Welcome" in self.run("crustline", "join", *options, server.id, expect=None)


class Capture(Place):
    def __init__(self, programs, base, space):
        super().__init__(programs, base, f"capture-{space}")
        self.space = space
        # As root, because the directory belongs to it.
        self.start("tcpdump", "-i", "outside", "-U", "-s", "0", "-Z", "root", "-w", "packets.pcap")
        wait_for("the capture starts", lambda: "listening on" in self.output())

    def packets(self):
        """The IPv4 packets so far."""
        time.sleep(0.5)
        data = (self.directory / "packets.pcap").read_bytes()
        position = 24
        while position + 16 <= len(data):
            length = struct.unpack_from("<I", data, position + 8)[0]
            frame = data[position + 16 : position + 16 + length]
            position += 16 + length
            if frame[12:14] == b"\x08\x00":
                yield frame[14:]


def address(packet, position):
    return ".".join(map(str, packet[position : position + 4]))


def goes_through_relay(packet):
    header = 4 * (packet[0] & 15)
    port = int.from_bytes(packet[header + 2 : header + 4], "big")
    return address(packet, 16) == TO_PUBLIC and packet[9] == 17 and port in TUNNEL_PORTS


def leaks(server_side, public_side, others):
    """What would tell somebody the address of the server."""
    found = []
    for packet in server_side.packets():
        if address(packet, 12) == SERVER and not goes_through_relay(packet):
            found.append(f"the server sends a packet to {address(packet, 16)}")
    raw = bytes(map(int, SERVER.split(".")))
    for packet in public_side.packets():
        if raw in packet[:20] or SECRET in packet:
            found.append("the public side gets a packet with the address")
    for machine in others:
        for file in machine.directory.rglob("*"):
            if file.is_file() and SECRET in file.read_bytes():
                found.append(f"{machine.directory.name} has the address in {file.name}")
    return sorted(set(found))


def connect_spaces():
    for space in SPACES.values():
        ip("netns", "add", space)
        ip("-n", space, "link", "set", "lo", "up")
    for name, own, other in (("server", SERVER, TO_SERVER), ("public", PUBLIC, TO_PUBLIC)):
        space, relay = SPACES[name], SPACES["relay"]
        ip("-n", space, "link", "add", "outside", "type", "veth", "peer", "name", name, "netns", relay)
        for where, link, one in ((space, "outside", own), (relay, name, other)):
            ip("-n", where, "address", "add", f"{one}/24", "dev", link)
            ip("-n", where, "link", "set", link, "up")
        ip("-n", space, "route", "add", "default", "via", other)
    # Without this, a direct connection would fail and could be overlooked.
    ip("netns", "exec", relay, "sysctl", "-qw", "net.ipv4.ip_forward=1")


def experiments(programs, base, machines):
    def machine(kind, name):
        machines.append(kind(programs, base, name))
        return machines[-1]

    captures = machine(Capture, "server"), machine(Capture, "public")
    hub, relay, player = machine(Hub, "hub"), machine(Relay, "relay"), machine(Player, "player")
    second = machine(Relay, "second relay")
    server, game = machine(Server, "server"), machine(Place, "game")
    game.space = "server"
    others = (hub, player)
    hub.serve()
    server.create()
    player.run("crustline", "create-player", "--network", NETWORK)
    first_place, second_place = zip(TUNNEL_PORTS, ("7000-7099", "7100-7199"))
    relay.serve(server, *first_place)
    second.serve(server, *second_place)
    game.start(sys.executable, "-c", GAME_SERVER)

    server.announce(hub, [relay, second])
    seconds = wait_for("the Hub lists the server", lambda: player.sees(server, hub))
    yield f"the Hub lists the server after {seconds:.1f} s"
    check(player.join(server, hub), "the player signs in")
    yield "a player signs in through the relay"
    port = re.search(r"game on port (\d+)", relay.output())[1]
    answer = player.run(sys.executable, "-c", GAME_CLIENT, port)
    check("answer to hello" in answer and TO_PUBLIC in answer, "the game answers")
    yield "the game answers a player through the relay"

    relay.stop(abruptly=True)
    seconds = wait_for("the second relay takes over", lambda: player.join(server, hub))
    yield f"after the end of the first relay, a player joins through the second in {seconds:.1f} s"

    second.stop(abruptly=True)
    wait_for("the node notices", lambda: server.output().count("the tunnel has ended") == 2)
    check(not player.join(server, hub), "nobody can join without the relay")
    # Time for several attempts to publish and to open a tunnel.
    time.sleep(20)
    relay.serve(server, *first_place)
    wait_for("the server is back", lambda: player.join(server, hub))
    yield "without the relay nobody can join, and with it the server is back"
    relay.stop(abruptly=True)
    server.stop()
    found = leaks(*captures, others)
    check(not found, "; ".join(found))
    yield "no packet and no file shows the address of the server"

    # Later than the capture, because the player has to know the address for it.
    relay.serve(server, *first_place)
    server.announce(hub, [relay])
    wait_for("the server is back", lambda: player.join(server, hub))
    for number in (7443, 7444, 27015):
        state = player.run(sys.executable, "-c", KNOCK, SERVER, number).strip()
        check(state == "closed", f"port {number} of the server is {state}")
    yield "who tries the ports of the server itself finds nothing"
    server.stop()

    server.announce(hub)
    wait_for("the check sees a public server", lambda: len(leaks(*captures, others)) >= 3)
    yield "the same check finds the address of a server without a relay"


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    programs = Path(sys.argv[1]).resolve()
    machines = []
    with tempfile.TemporaryDirectory() as base:
        try:
            connect_spaces()
            for result in experiments(programs, Path(base), machines):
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
            for space in SPACES.values():
                subprocess.run(["ip", "netns", "delete", space], capture_output=True)


if __name__ == "__main__":
    main()
