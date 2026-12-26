"""Makes everything that check.py needs: a test network, releases, installers.

    uv run --project release python packaging/tests/prepare.py WORK_DIRECTORY [--image]

The keys are made here and are for this test only.
"""

import argparse
import hashlib
import platform
import re
import shutil
import subprocess
import sys
from pathlib import Path

from crust_release.cli import main as crust_release

SOURCE = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(SOURCE / "packaging"))

import build  # noqa: E402

NETWORK = "0011223344556677"
HUB_PORT = 18443
FILE_PORT = 18080
SIGNERS = ("alice", "bob")
IS_WINDOWS = platform.system() == "Windows"
SUFFIX = ".exe" if IS_WINDOWS else ""


class Repository:
    def __init__(self, base):
        self.base = base
        self.directory = base / "site/updates"
        self.options = ("--repo", self.directory, "--staging", base / "staging")
        for name in ("alice", "bob", "carol", "online-1", "online-2"):
            self.run("test-key", name, "--out", base / "keys")
        shutil.copy(SOURCE / "release/profiles/poc.toml", base / "profile.toml")
        self.run("init", *self.options, "--profile", base / "profile.toml")
        self.sign_and_publish()

    def run(self, *arguments):
        if crust_release([str(argument) for argument in arguments]) != 0:
            sys.exit(f"crust-release {arguments[0]} has failed")

    def sign_and_publish(self):
        # The priority channel, which `init` creates, needs all three.
        for name in ("alice", "bob", "carol"):
            key = self.base / f"keys/{name}.pem"
            self.run("sign", *self.options, "--key", key, "--yes")
        self.run("publish", *self.options, "--online-key", self.base / "keys/online-1.pem")

    def release(self, version, artifacts, *options, channel="stable"):
        chosen = [
            part for name, file in artifacts.items() for part in ("--artifact", f"{name}={file}")
        ]
        self.run(
            "add-release", *self.options, "--channel", channel, "--version", version,
            *chosen, *options,
        )  # fmt: skip
        self.sign_and_publish()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("work", type=Path)
    parser.add_argument("--image", action="store_true", help="also make a container image")
    options = parser.parse_args()
    work = options.work.resolve()
    work.mkdir(parents=True)

    target = build.WINDOWS if IS_WINDOWS else build.LINUX
    programs = build.cargo(target, ["crustline-hub", "crustline-node", "crustline-client"], True)
    tools = work / "programs"
    tools.mkdir()
    for name in ("crustline-hub", "crustline"):
        shutil.copy(programs / (name + SUFFIX), tools)

    output = subprocess.run(
        [tools / ("crustline-hub" + SUFFIX), "init", "--network", NETWORK],
        cwd=work, check=True, capture_output=True, text=True,
    ).stdout  # fmt: skip
    hub_id = re.search(r"HubID: (\w{64})", output)[1]

    repository = Repository(work)
    root = (repository.directory / "metadata/1.root.json").read_bytes()
    distribution = work / "distribution"
    distribution.mkdir()
    (distribution / "1.root.json").write_bytes(root)
    (distribution / "distribution.toml").write_text(
        f"""\
name = "Installation test"
test = true
trial_seconds = 15
network = "{NETWORK}"
repo_id = "{hashlib.sha256(root).hexdigest()}"
hubs = ["https://127.0.0.1:{HUB_PORT}#{hub_id}"]
sources = ["http://127.0.0.1:{FILE_PORT}/updates/"]

[[games]]
id = "org.example.game"
name = "Example Game"
port = 27015
"""
    )

    command = [
        sys.executable, SOURCE / "packaging/build.py", "--debug",
        "--distribution", distribution, "--out", work / "site/install",
        # The first address does not work, as it can happen to an owner.
        "--url", f"http://127.0.0.1:{FILE_PORT}/missing/",
        "--url", f"http://127.0.0.1:{FILE_PORT}/install/",
    ]  # fmt: skip
    if options.image:
        command += ["--image", "1.0.0"]
    subprocess.run(command, check=True)

    machine = "windows-x86_64" if IS_WINDOWS else "linux-x86_64"
    artifacts = {machine: programs / ("crustd" + SUFFIX)}
    if options.image:
        (image,) = (work / "site/install").glob("*.tar")
        artifacts["docker-x86_64"] = image
    repository.release("1.0.0", artifacts)
    # What the repository looks like after each release, for the test to publish.
    releases = work / "releases"
    shutil.copytree(repository.directory, releases / "1.0.0")
    working = programs / ("crustd" + SUFFIX)
    # Ends at once, because it does not know the options of the node.
    broken = programs / ("crustline" + SUFFIX)
    for version, program in {"1.1.0": working, "1.2.0": broken, "1.3.0": working}.items():
        repository.release(version, {machine: program})
        shutil.copytree(repository.directory, releases / version)
    critical = ("--type", "CRITICAL")
    repository.release("1.4.0", {machine: working}, *critical, channel="stable-priority")
    shutil.copytree(repository.directory, releases / "1.4.0")
    shutil.rmtree(repository.directory)
    shutil.copytree(releases / "1.0.0", repository.directory)


if __name__ == "__main__":
    main()
