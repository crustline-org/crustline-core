"""The release tool and the updater together: experiments E7 and E8 on one machine.

These tests need the updater, which is a separate program in another language:

    cargo build --manifest-path ../crates/crust-updater/Cargo.toml
    CRUST_UPDATER=../crates/crust-updater/target/debug/crust-updater uv run pytest
"""

import functools
import hashlib
import os
import platform
import shutil
import subprocess
import threading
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


@pytest.fixture
def node(team):
    """An installation that trusts the team's repository."""
    program = os.environ.get("CRUST_UPDATER")
    if not program:
        pytest.skip("CRUST_UPDATER is not set")
    team.start()
    root = team.repo / "metadata/1.root.json"
    directory = team.base / "node"

    def run(*args, expect=0):
        command = [str(Path(program).resolve()), "--root", str(directory), *map(str, args)]
        result = subprocess.run(command, capture_output=True, text=True, timeout=60)
        assert result.returncode == expect, result.stderr
        return result.stdout + result.stderr

    repo_id = hashlib.sha256(root.read_bytes()).hexdigest()
    run("init", "--trusted-root", root, "--repo-id", repo_id)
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
    (file,) = (team.repo / "targets/stable").iterdir()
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
