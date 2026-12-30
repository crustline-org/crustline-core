"""Installs a node beside a real FasterMP server without any questions.

    python3 packaging/tests/check_auto.py WORK_DIRECTORY SIXM_SERVER

The same rules as for check.py. The panel here is a small imitation that checks
no signatures: how a node proves itself is tested in crustline-node.
"""

import json
import os
import pwd
import queue
import re
import shutil
import stat
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from check import (
    HUB_PORT,
    PHRASE,
    ROOT,
    check,
    install,
    publish,
    run,
    serve_files,
    server_id,
    setup,
    start_hub,
    wait_for,
)  # fmt: skip

CODE = "K7M4-Q2XP"
PANEL_PORT = 18090
PANEL = f"http://localhost:{PANEL_PORT}"
# Nobody connects to it, because the server stays private.
ADDRESS = "9.9.9.9"
GAME_PORT = 31044
USER = "sixm-owner"
SETTINGS = f"""\
# The settings of a real owner
who = "home"  # with a comment
open_port = false
bind = "127.0.0.1:{GAME_PORT}"
max_players = 40

[list]
name = "Night City"

[convars]
greeting = "hello"
"""


class Panel(BaseHTTPRequestHandler):
    address = None
    links = 0
    # What the page in the browser hears from the installer, and says to it.
    reports = []
    choices = {}
    requests = queue.Queue()
    answers = queue.Queue()

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        for answer in body.get("answers", ()):
            self.answers.put(answer)
        match self.path.rsplit("/", 1)[1]:
            case "begin":
                reply = {"nonce": "00" * 32, "address": self.address}
            case "open":
                reply = {"session": "session"}
            case "poll":
                try:
                    reply = {"requests": [self.requests.get(timeout=2)]}
                except queue.Empty:
                    reply = {"requests": []}
            case "setup":
                self.reports.append(body)
                answer = self.choices.get(body["step"]) if body["question"] else None
                reply = {"is_known": body["code"] == CODE, "answer": answer}
            case "link":
                Panel.links += 1
                reply = {"link": f"{PANEL}/#link-{self.links}"}
            case _:
                reply = {}
        content = json.dumps(reply).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(content)))
        self.end_headers()
        try:
            self.wfile.write(content)
        except BrokenPipeError:
            pass  # the node was restarted meanwhile

    def log_message(self, *_):
        pass


def ask(method, path, body=None):
    """What the panel asks the node for its owner."""
    number = time.monotonic_ns() % 2**32
    request = {"id": number, "method": method, "path": path}
    if body is not None:
        request["body"] = body
    Panel.requests.put(request)
    while (answer := Panel.answers.get(timeout=30))["id"] != number:
        pass
    check(answer["status"] == 200, f"the panel can ask for {path}")
    return answer["body"]


class Service:
    """A game server that systemd runs, as its documentation recommends."""

    def __init__(self, program, number):
        self.name = f"sixm-check@{number}.service"
        self.directory = Path(pwd.getpwnam(USER).pw_dir) / f"game-{number}"
        self.directory.mkdir()
        program = shutil.copy(program, self.directory / "sixm-server")
        settings = self.directory / "server.toml"
        text = SETTINGS.replace(str(GAME_PORT), str(GAME_PORT + number))
        settings.write_text(text.replace("Night City", f"Night City {number}"))
        account = pwd.getpwnam(USER)
        for path in (self.directory, program, settings):
            os.chown(path, account.pw_uid, account.pw_gid)
        unit = Path("/etc/systemd/system") / self.name
        unit.write_text(
            f"[Service]\nUser={USER}\nWorkingDirectory={self.directory}\n"
            f"ExecStart={program}\nStandardInput=null\n"
        )
        run("systemctl", "daemon-reload")

    def start(self):
        run("systemctl", "start", self.name)

    def process(self):
        return run("systemctl", "show", "--property=MainPID", "--value", self.name).strip()

    def is_connected(self):
        log = run("journalctl", "--no-pager", "--unit", self.name)
        return "connected to the Crustline node" in log


def check_guided(work, automatic, program):
    """The page in the browser of the owner sees everything and answers."""
    output = install(work, *automatic, "--code", "AAAA-AAAA", expect=1)
    check("has expired" in output, "a wrong code changes nothing")
    check(not ROOT.exists(), "not even a directory")

    one, two = Service(program, 1), Service(program, 2)
    guided = (*automatic, "--code", CODE.lower())
    starter = threading.Timer(5, one.start)
    starter.start()
    Panel.choices = {"restart": "now"}
    print(install(work, *guided))
    steps = list(dict.fromkeys(report["step"] for report in Panel.reports[1:]))
    print(steps)
    expected = ["searching", "no_game", "installing", "restart", "restarting", "done"]
    check(steps == expected, "the page sees every step, also that no game was running")
    (server,) = Panel.reports[-1]["servers"]
    check(server["name"] == "Night City 1" and server["max_players"] == 40, "and the server")
    check(server["link"].startswith(f"{PANEL}/"), "and can make the visitor its owner")
    wait_for(one.is_connected, "the game server was restarted and finds its node")

    two.start()
    wait_for((two.directory / "sixm-server.cert").exists, "a second game server runs")
    before = one.process(), two.process()
    Panel.reports.clear()
    Panel.choices = {"choose": [0, 1], "restart": {"at": int(time.time() * 1000) + 45_000}}
    first = server_id()
    output = install(work, *guided)
    print(output)
    check(Panel.reports[-1]["restart_at"], "the page knows when it restarts")
    names = [server["name"] for server in Panel.reports[-1]["servers"]]
    check(names == ["Night City 1", "Night City 2"], "both are chosen")
    check(server_id() == first, "the first one keeps its node")
    second = ROOT.with_name("crustline-2")
    status = run("/usr/local/bin/crustline-setup-2", "status")
    print(status)
    check("Service:    running" in status and first not in status, "the second has its own")
    check(two.process() == before[1], "nothing restarts before the time")
    wait_for(two.is_connected, "it restarts at the chosen time and finds its node", 70)
    check(one.process() == before[0], "without the one that did not need it")
    for root in (second, ROOT):
        run(root / "boot/crustline-setup", "uninstall", "--delete-data")
        (root / "recovery-phrase.txt").unlink()
        root.rmdir()
    for service in (one, two):
        run("systemctl", "stop", service.name)


class Game:
    def __init__(self, program, directory):
        self.program, self.directory = program, directory
        self.log = directory.parent / "game.log"

    def start(self):
        user = ("setpriv", f"--reuid={USER}", f"--regid={USER}", "--clear-groups")
        self.process = subprocess.Popen(
            [*user, self.program], cwd=self.directory, stdin=subprocess.PIPE,
            stdout=self.log.open("w"), stderr=subprocess.STDOUT,
        )  # fmt: skip

    def stop(self):
        self.process.kill()
        self.process.wait()

    def output(self):
        return self.log.read_text(errors="replace")


def pretend_firewall(work):
    """A real one could cut off the machine that runs this test."""
    directory = work / "firewall"
    directory.mkdir()
    calls = directory / "calls"
    program = directory / "ufw"
    program.write_text(f'#!/bin/sh\necho "$@" >>{calls}\necho "Status: active"\n')
    program.chmod(0o755)
    os.environ["PATH"] = f"{directory}:{os.environ['PATH']}"
    return calls


# It refuses only the port of the node, so that the machine stays reachable.
RULES = """
table inet crustline_test {
    chain input {
        type filter hook input priority 0; policy accept;
        iifname "lo" accept
        tcp dport != 7443 accept
        udp dport != 7443 accept
        meta l4proto != { tcp, udp } accept
        counter reject
    }
}
"""


def check_rules(work, automatic):
    """A firewall without ufw or firewalld."""
    unit = "crustline-firewall"

    def added():
        return run("nft", "list", "table", "inet", "crustline_test").count('comment "crustline"')

    file = work / "rules.nft"
    file.write_text(RULES)
    run("nft", "-f", file)
    output = install(work, *automatic)
    check("Opened port 7443" in output, "the port is opened in rules for nft")
    check(added() == 2, "with one rule for TCP and one for UDP")
    run("systemctl", "is-enabled", unit)
    run("systemctl", "stop", unit)
    check(added() == 0, "they go with the service")
    run("systemctl", "start", unit)
    check(added() == 2, "and come back with it, as after a restart of the machine")
    setup("open-ports")
    check(added() == 2, "the command for it adds none twice")
    run("nft", "delete", "table", "inet", "crustline_test")


def main():
    work, program = (Path(argument).resolve() for argument in sys.argv[1:])
    check(not ROOT.exists(), "the machine has no node yet")
    text = (work / "distribution/distribution.toml").read_text()
    repo_id = re.search(r'repo_id = "(\w+)"', text)[1]
    publish(work, "1.0.0")
    serve_files(work / "site")
    panel = ThreadingHTTPServer(("127.0.0.1", PANEL_PORT), Panel)
    threading.Thread(target=panel.serve_forever, daemon=True).start()

    run("useradd", "--create-home", USER)
    account = pwd.getpwnam(USER)
    directory = Path(account.pw_dir) / "game"
    directory.mkdir()
    program = shutil.copy(program, directory / "sixm-server")
    settings = directory / "server.toml"
    settings.write_text(SETTINGS)
    settings.chmod(0o640)
    for path in (directory, program, settings):
        os.chown(path, account.pw_uid, account.pw_gid)
    game = Game(program, directory)
    hub = start_hub(work)
    automatic = ("--auto", "--remote-panel", PANEL, "--repo-id", repo_id)
    try:
        output = install(work, *automatic, expect=1)
        check("Start it and run this again" in output, "without a game server, it says so")
        check(not (ROOT / "config/crustd.toml").exists(), "and sets nothing up")
        game.start()
        wait_for((directory / "sixm-server.cert").exists, "the game server has a certificate")
        output = install(work, *automatic, expect=1)
        check("--address HOST:PORT" in output, "an unknown address is asked for")
        check(settings.read_text() == SETTINGS, "the game server is not touched before that")

        Panel.address = ADDRESS
        output = install(work, *automatic)
        print(output)
        check(f"{PANEL}/#link-1" in output, "the last line is the link to the panel")
        text = settings.read_text()
        check(all(line in text for line in SETTINGS.splitlines()), "the settings are kept")
        mode = settings.stat()
        check(stat.S_IMODE(mode.st_mode) == 0o640, "with the same rights")
        backup = directory / "server.toml.before-crustline"
        check(backup.read_text() == SETTINGS, "the earlier settings are beside them")
        owners = {path.stat().st_uid for path in directory.rglob("*")}
        check(owners == {account.pw_uid}, "everything still belongs to the owner of the game")
        phrase_file = ROOT / "recovery-phrase.txt"
        check(re.match(PHRASE, phrase_file.read_text().strip()), "the phrase is in its file")
        check(stat.S_IMODE(phrase_file.stat().st_mode) == 0o600, "that nobody else can read")
        check("Opened port" not in output, "it claims to open a firewall only if there is one")
        check("listed" not in setup("status").split(f":{HUB_PORT}")[-1], "no list has it yet")

        game.stop()
        game.start()
        connected = "connected to the Crustline node"
        wait_for(lambda: connected in game.output(), "the game server finds the node")
        card = ask("GET", "/api/card")
        print(card)
        check(card["name"] == "Night City", "the panel shows the name of the game server")
        check(f"{ADDRESS}:{GAME_PORT}" in json.dumps(card), "and its public address")
        print(ask("GET", "/api/overview"))

        first = server_id()
        check_rules(work, automatic)
        calls = pretend_firewall(work)
        output = install(work, *automatic)
        allowed = calls.read_text().split("\n")
        check({"allow 7443/tcp", "allow 7443/udp"} <= set(allowed), "ufw is told about the port")
        check("Opened port 7443" in output, "and the owner too")
        check(server_id() == first, "running it again keeps the server")
        check("24 words" not in output, "and does not speak of a new key")
        check(settings.read_text() == text, "and changes nothing in the game server")
        check(f"{PANEL}/#link-" in setup("panel"), "a new link is there at any time")
        check("http://127.0.0.1:" in setup("panel", "--local"), "the own panel is still there")
        output = setup("uninstall", "--delete-data")
        check(str(phrase_file) in output and phrase_file.exists(), "the phrase is never deleted")
        unit = Path("/etc/systemd/system/crustline-firewall.service")
        check(not unit.exists(), "the service for the firewall is gone")
        phrase_file.unlink()
        ROOT.rmdir()
        check(not ROOT.exists(), "and nothing else is left")
        game.stop()
        check_guided(work, automatic, program)
    except BaseException:
        if game.log.exists():
            print(game.output()[-4000:])
        raise
    finally:
        hub.kill()
        if hasattr(game, "process"):
            game.stop()  # once more does no harm
    print("All checks have passed.")


if __name__ == "__main__":
    main()
