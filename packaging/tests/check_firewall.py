#!/usr/bin/env python3
"""Checks the rules that the installer adds to nft and iptables.

    sudo unshare --net python3 packaging/tests/check_firewall.py PROGRAM

It needs a network of its own, so that nothing can cut off the machine.
"""

import fcntl
import socket
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

SIOCSIFFLAGS, IFF_UP = 0x8914, 1
PORT, BLOCKED = 7443, "127.0.0.9"
SETTINGS = f"""
name = "Test"
game = "app.fastermp"
address = "192.0.2.7:31000"
visibility = "private"
listen = "0.0.0.0:{PORT}"

[door]
"""
# The rule for BLOCKED is what an owner may have: it has to stay in force.
POLICY = f"""
table inet filter {{
    chain input {{
        type filter hook input priority 0; policy drop;
        ip saddr {BLOCKED} drop
        tcp dport 22 accept
    }}
}}
"""
LAST = f"""
table inet guard {{
    chain input {{
        type filter hook input priority 0; policy accept;
        ip saddr {BLOCKED} drop
        tcp dport 22 accept
        counter reject
    }}
}}
"""
OPEN = """
table inet filter {
    chain input {
        type filter hook input priority 0; policy accept;
        tcp dport 23 drop
    }
}
"""


def run(*command, stdin=None):
    result = subprocess.run(
        command, input=stdin, text=True, capture_output=True, check=False
    )
    if result.returncode:
        sys.exit(f"{command} has failed: {result.stdout}{result.stderr}")
    return result.stdout


def check(condition, what):
    print("ok  " if condition else "FAIL", what)
    if not condition:
        sys.exit(1)


def reaches(source="127.0.0.1"):
    with socket.create_server(("127.0.0.1", PORT)) as server, socket.socket() as client:
        server.settimeout(0.7)
        client.bind((source, 0))
        client.setblocking(False)
        try:
            client.connect(("127.0.0.1", PORT))
        except BlockingIOError:
            pass
        try:
            server.accept()[0].close()
            return True
        except TimeoutError:
            return False


def main():
    program = str(Path(sys.argv[1]).resolve())
    routes = Path("/proc/net/route").read_text().splitlines()
    check(len(routes) < 2, "this is a network of its own")
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as lo:
        fcntl.ioctl(lo, SIOCSIFFLAGS, struct.pack("16sH14x", b"lo", IFF_UP))
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory) / "crustline-2"
        (root / "config").mkdir(parents=True)
        (root / "config/crustd.toml").write_text(SETTINGS)

        def firewall(state):
            run(program, "--root", str(root), "firewall", state)

        def cycle(name, show, setup):
            setup()
            before = show()
            check(not reaches(), f"{name}: the port is closed")
            firewall("on")
            opened = show()
            check(reaches(), f"{name}: the port is open")
            check(not reaches(BLOCKED), f"{name}: what the owner blocks stays blocked")
            check(
                opened.count("crustline-2") == 2,
                f"{name}: one rule for TCP, one for UDP",
            )
            firewall("on")
            check(show() == opened, f"{name}: once more changes nothing")
            firewall("off")
            check(show() == before, f"{name}: nothing is left of it")

        def nft(rules):
            # Answers of the server come in over the same interface here.
            answers = "ct state established accept\n        tcp dport 22 accept"
            rules = rules.replace("tcp dport 22 accept", answers)
            return lambda: run("nft", "-f", "-", stdin="flush ruleset\n" + rules)

        def rules():
            return run("nft", "--stateless", "list", "ruleset")

        cycle("nft, policy", rules, nft(POLICY))
        cycle("nft, last rule", rules, nft(LAST))
        nft(OPEN)()
        before = rules()
        firewall("on")
        check(rules() == before, "nft, open: there is nothing to do")

        def iptables(*last):
            def setup():
                run("nft", "flush", "ruleset")
                run("iptables", "-A", "INPUT", "-s", BLOCKED, "-j", "DROP")
                established = ("-m", "conntrack", "--ctstate", "ESTABLISHED")
                run("iptables", "-A", "INPUT", *established, "-j", "ACCEPT")
                run("iptables", *last)

            return setup

        def listed():
            return run("iptables", "-S")

        cycle("iptables, policy", listed, iptables("-P", "INPUT", "DROP"))
        run("iptables", "-P", "INPUT", "ACCEPT")
        cycle("iptables, last rule", listed, iptables("-A", "INPUT", "-j", "REJECT"))
    print("All checks have passed.")


if __name__ == "__main__":
    main()
