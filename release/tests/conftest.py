"""A small release team that drives the tool only through its command line."""

import json
import shutil
from dataclasses import dataclass
from pathlib import Path

import pytest

from crust_release.cli import main

PROFILE = Path(__file__).parent.parent / "profiles/poc.toml"


@dataclass
class Team:
    base: Path
    capsys: pytest.CaptureFixture

    @property
    def repo(self) -> Path:
        return self.base / "repo"

    @property
    def staging(self) -> Path:
        return self.base / "staging"

    def run(self, *args: object) -> tuple[int, str, str]:
        self.capsys.readouterr()
        code = main([str(a) for a in args])
        captured = self.capsys.readouterr()
        return code, captured.out, captured.err

    def ok(self, *args: object) -> str:
        code, out, err = self.run(*args)
        assert code == 0, err
        return out

    def fails(self, *args: object) -> str:
        code, _, err = self.run(*args)
        assert code == 1, "the command was expected to fail"
        return err

    def key(self, name: str) -> Path:
        return self.base / "keys" / f"{name}.pem"

    def dirs(self, staging: Path | None = None) -> list[object]:
        return ["--repo", self.repo, "--staging", staging or self.staging]

    def init(self) -> None:
        self.ok("init", *self.dirs(), "--profile", self.base / "profile.toml")

    def sign(self, name: str, *extra: object, staging: Path | None = None) -> str:
        return self.ok("sign", *self.dirs(staging), "--key", self.key(name), "--yes", *extra)

    def add_args(self, channel: str, version: str, content: bytes, *extra: object) -> list[object]:
        build = self.base / f"crustd-{version}"
        build.write_bytes(content)
        return [
            "add-release",
            *self.dirs(),
            "--channel",
            channel,
            "--version",
            version,
            "--artifact",
            f"linux-x86_64={build}",
            *extra,
        ]

    def add(self, channel: str, version: str, content: bytes = b"program", *extra: object) -> None:
        self.ok(*self.add_args(channel, version, content, *extra))

    def publish_args(self, online_key: str = "online-1") -> list[object]:
        return ["publish", *self.dirs(), "--online-key", self.key(online_key)]

    def publish(self, online_key: str = "online-1") -> str:
        return self.ok(*self.publish_args(online_key))

    def replace_key(self, old: str, new: str) -> None:
        """Give all places of one key in the profile to another."""
        path = self.base / "profile.toml"
        text = path.read_text()
        for before, after in (
            (f'"{old}"', f'"{new}"'),
            (f"{old} = ", f"{new} = "),
            (f"keys/{old}.", f"keys/{new}."),
        ):
            assert before in text
            text = text.replace(before, after)
        path.write_text(text)

    def start(self) -> None:
        """Create the repository and publish its first, empty state."""
        self.init()
        self.sign("alice")
        self.sign("bob")
        self.sign("carol")
        self.publish()

    def metadata(self, name: str) -> dict:
        return json.loads((self.repo / "metadata" / name).read_bytes())

    def copy_staging(self, name: str) -> Path:
        copy = self.base / name
        shutil.copytree(self.staging, copy)
        return copy


@pytest.fixture
def team(tmp_path: Path, capsys: pytest.CaptureFixture) -> Team:
    team = Team(tmp_path, capsys)
    shutil.copy(PROFILE, tmp_path / "profile.toml")
    for name in ("alice", "bob", "carol", "online-1", "online-2"):
        team.ok("test-key", name, "--out", tmp_path / "keys")
    return team
