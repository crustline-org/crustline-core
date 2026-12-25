"""The release tool, the updater and Hubs together: experiments E7 and E8 on one machine.

These tests need the other programs, which are written in another language:

    cargo build --package crust-updater --package crust-mirror --package crustline-hub
    CRUST_PROGRAMS=../target/debug uv run pytest
"""

import functools
import hashlib
import os
import platform
import re
import shutil
import subprocess
import threading
import time
from contextlib import contextmanager
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

pytestmark = pytest.mark.skipif(platform.system() != "Linux", reason="releases a Linux file")

PLATFORM = f"linux-{platform.machine()}"


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


@contextmanager
def serve(directory: Path):
    """Offer a repository with an ordinary file server, as any mirror could."""
    handler = functools.partial(QuietHandler, directory=directory)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        yield f"http://127.0.0.1:{server.server_port}/"
        server.shutdown()


def program_path(name: str) -> str:
    directory = os.environ.get("CRUST_PROGRAMS")
    if not directory:
        pytest.skip("CRUST_PROGRAMS is not set")
    return str((Path(directory) / name).resolve())


def repo_id(team) -> str:
    return hashlib.sha256((team.repo / "metadata/1.root.json").read_bytes()).hexdigest()


@pytest.fixture
def node(team):
    """An installation that trusts the team's repository."""
    program = program_path("crust-updater")
    team.start()
    root = team.repo / "metadata/1.root.json"
    directory = team.base / "node"

    def run(*args, expect=0):
        command = [program, "--root", str(directory), *map(str, args)]
        result = subprocess.run(command, capture_output=True, text=True, timeout=60)
        assert result.returncode == expect, result.stderr
        return result.stdout + result.stderr

    run("init", "--trusted-root", root, "--repo-id", repo_id(team))
    return run


def release(team, version, content, signers):
    build = team.base / f"build-{version}"
    build.write_bytes(content)
    artifact = f"{PLATFORM}={build}"
    team.ok(
        "add-release", *team.dirs(), "--channel", "stable", "--version", version,
        "--artifact", artifact,
    )  # fmt: skip
    for name in signers:
        team.sign(name)


def program(team, version):
    return team.base / f"node/releases/{version}/crustd"


def test_release_with_two_of_three_signatures_is_installed(team, node):
    release(team, "1.0.0", b"one", ["alice", "bob"])
    team.publish()
    with serve(team.repo) as hub:
        assert "Installed 1.0.0" in node("install", "--source", hub)
    assert program(team, "1.0.0").read_bytes() == b"one"


def test_release_with_one_signature_does_not_reach_the_node(team, node):
    release(team, "1.0.0", b"one", ["alice"])
    team.fails(*team.publish_args())
    with serve(team.repo) as hub:
        assert "no release" in node("install", "--source", hub, expect=1)


def test_updates_continue_from_an_independent_mirror(team, node):
    release(team, "1.0.0", b"one", ["alice", "bob"])
    team.publish()
    mirror = team.base / "mirror"
    shutil.copytree(team.repo, mirror)
    with serve(team.repo) as hub:
        node("install", "--source", hub)

    # The original server is gone. The team makes a release and hands it to the mirror.
    release(team, "1.1.0", b"two", ["bob", "carol"])
    team.publish()
    shutil.copytree(team.repo, mirror, dirs_exist_ok=True)
    with serve(mirror) as other:
        assert "Installed 1.1.0" in node("install", "--source", hub, "--source", other)
    assert program(team, "1.1.0").read_bytes() == b"two"
    assert "Installed 1.1.0" in node("status")


def test_file_changed_by_a_mirror_is_refused(team, node):
    release(team, "1.0.0", b"one", ["alice", "bob"])
    team.publish()
    (file,) = (team.repo / "targets/stable").glob(f"*{PLATFORM}")
    file.write_bytes(b"onE")
    with serve(team.repo) as hub:
        output = node("install", "--source", hub, expect=1)
    assert "differs from its signed description" in output
    assert not program(team, "1.0.0").exists()


def test_node_understands_a_mandatory_release(team, node):
    build = team.base / "build"
    build.write_bytes(b"fix")
    team.ok(
        "add-release", *team.dirs(), "--channel", "stable-priority", "--version", "1.0.1",
        "--artifact", f"{PLATFORM}={build}", "--type", "MANDATORY",
        "--min-supported-version", "1.0.0", "--enforce-after", "2027-06-01T00:00:00Z",
    )  # fmt: skip
    for name in ("alice", "bob", "carol"):
        team.sign(name)
    team.publish()
    with serve(team.repo) as hub:
        assert "Mandatory" in node("check", "--source", hub)


NETWORK = "0011223344556677"


class Hub:
    """A Hub process that carries the updates of a team."""

    def __init__(self, team, name, *options):
        directory = team.base / name
        directory.mkdir()
        root = team.repo / "metadata/1.root.json"
        identity = directory / "hub.identity"
        init = [program_path("crustline-hub"), "init", "--network", NETWORK, "--identity", identity]
        subprocess.run(list(map(str, init)), check=True, stdout=subprocess.DEVNULL)
        # The updater does not know Hub identities, so it needs plain HTTP here.
        command = [
            program_path("crustline-hub"), "--listen", "127.0.0.1:0", "--plain-http",
            "--identity", identity, "--database", directory / "hub.db",
            "--mirror", f"{root}={repo_id(team)}", "--mirror-data", directory / "mirror",
            *options,
        ]  # fmt: skip
        self.process = subprocess.Popen(list(map(str, command)), stdout=subprocess.PIPE, text=True)
        line = self.process.stdout.readline()
        self.url = re.fullmatch(r"listening on (http://\S+)\n", line)[1]
        self.updates = f"{self.url}/crustline/v1/mirror/{repo_id(team)}/"

    def stop(self):
        self.process.kill()
        self.process.wait()
        self.process.stdout.close()


@pytest.fixture
def start_hub(team):
    hubs = []

    def start(name, *options):
        hubs.append(Hub(team, name, *options))
        return hubs[-1]

    yield start
    for hub in hubs:
        hub.stop()


def offer(repository: Path, hub: Hub):
    command = [
        program_path("crust-offer"), "--repo", str(repository),
        "--network", NETWORK, "--hub", hub.url,
    ]  # fmt: skip
    return subprocess.run(command, capture_output=True, text=True, timeout=60)


def test_release_travels_through_hubs_without_the_team(team, node, start_hub):
    first = start_hub("hub-a")
    second = start_hub("hub-b", "--peer", first.url, "--sync-interval", 1)
    release(team, "1.0.0", b"one", ["alice", "bob"])
    team.publish()
    result = offer(team.repo, first)
    assert result.returncode == 0, result.stderr

    deadline = time.monotonic() + 30
    while "release 1.0.0" not in node(
        "check", "--source", first.updates, "--source", second.updates
    ):
        assert time.monotonic() < deadline
    files = team.base / "hub-b/mirror" / repo_id(team) / "public/targets/stable"
    while len(list(files.glob("*"))) < 2:
        assert time.monotonic() < deadline
        time.sleep(0.1)

    # The first Hub and the team's own copy are gone.
    first.stop()
    shutil.rmtree(team.repo / "targets")
    assert "Installed 1.0.0" in node("install", "--source", second.updates)
    assert program(team, "1.0.0").read_bytes() == b"one"


def test_hub_refuses_what_a_stranger_changed(team, node, start_hub):
    hub = start_hub("hub")
    release(team, "1.0.0", b"one", ["alice", "bob"])
    team.publish()
    stranger = team.base / "stranger"
    shutil.copytree(team.repo, stranger)
    (file,) = (stranger / "targets/stable").glob(f"*{PLATFORM}")
    file.write_bytes(b"onE")
    result = offer(stranger, hub)
    assert result.returncode == 1
    assert "differs from its signed description" in result.stderr
    node("install", "--source", hub.updates, expect=1)
    assert not program(team, "1.0.0").exists()

    # The stranger could not spoil it for the team either.
    assert offer(team.repo, hub).returncode == 0
    assert "Installed 1.0.0" in node("install", "--source", hub.updates)


def test_nodes_and_hubs_follow_replaced_keys(team, node, start_hub):
    hub = start_hub("hub")
    release(team, "1.0.0", b"one", ["alice", "bob"])
    team.publish()
    offer(team.repo, hub)
    node("install", "--source", hub.updates)

    # Carol and the first online key are replaced, and the old copy comes back later.
    old = team.base / "old"
    shutil.copytree(team.repo, old)
    for name in ("dave", "online-3"):
        team.ok("test-key", name, "--out", team.base / "keys")
    team.replace_key("carol", "dave")
    team.replace_key("online-1", "online-3")
    team.ok("change-keys", *team.dirs(), "--profile", team.base / "profile.toml")
    for name in ("alice", "bob", "dave"):
        team.sign(name)
    team.publish("online-3")
    release(team, "1.0.1", b"two", ["alice", "dave"])
    team.publish("online-3")

    result = offer(team.repo, hub)
    assert result.returncode == 0, result.stderr
    assert "Installed 1.0.1" in node("install", "--source", hub.updates)

    # The retired online key can no longer make a Hub or a node believe anything.
    team.ok("refresh", "--repo", old, "--online-key", team.key("online-1"))
    result = offer(old, hub)
    assert "422" in result.stderr or "409" in result.stderr
    with serve(old) as mirror:
        node("check", "--source", mirror, expect=1)
