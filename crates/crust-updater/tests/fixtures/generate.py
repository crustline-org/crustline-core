"""Regenerate the repositories used by the updater's tests.

Run from the root of the Crustline repository:

    uv run --project release python crates/crust-updater/tests/fixtures/generate.py

`older` and `newer` come from the release tool. The others are repositories the
tool refuses to publish, so they are built from `newer` by hand. The keys are
generated on every run and never written to disk.
"""

import json
import shutil
import tempfile
from collections.abc import Callable, Iterable
from datetime import UTC, datetime, timedelta
from pathlib import Path

from crust_release import publish, staging
from crust_release.cli import main
from crust_release.keys import load_signer
from crust_release.profile import load_profile
from crust_release.releases import Release
from crust_release.repository import Repository, serialize
from crust_release.staging import Staging
from securesystemslib.signer import CryptoSigner
from tuf.api.metadata import Metadata, MetaFile, Targets

HERE = Path(__file__).parent
PROFILE = HERE.parents[3] / "release/profiles/poc.toml"

# Tests pass their own clock to the updater, so the fixtures never expire.
# `verify` inside the tool uses the real clock: generate them near this date.
NOW = datetime(2026, 12, 25, 12, tzinfo=UTC)

TEAM = ("alice", "bob", "carol")
REGULAR = Release("stable", "crustd", "1.0.0", "linux-x86_64")
CRITICAL = Release("stable-priority", "crustd", "1.0.1", "linux-x86_64", type="CRITICAL")
CONTENT = {REGULAR: b"release 1.0.0\n", CRITICAL: b"release 1.0.1\n"}


class Generator:
    def __init__(self, work: Path):
        self.work = work
        self.repository = Repository(work / "repository")
        keys = work / "keys"
        for name in (*TEAM, "online-1", "online-2"):
            # One team member uses Ed25519, so both permitted algorithms are covered.
            algorithm = "ed25519" if name == "carol" else "p256"
            assert main(["test-key", name, "--out", str(keys), "--algorithm", algorithm]) == 0
        self.signers = {
            name: load_signer(keys / f"{name}.pem") for name in (*TEAM, "online-1", "online-2")
        }
        shutil.copy(PROFILE, work / "profile.toml")

    def publish(self, stage: Callable[[Staging], None]) -> None:
        area = Staging(self.work / "staging")
        stage(area)
        for name in TEAM:
            staging.sign(area, area.load(self.repository, NOW), self.signers[name])
        publish.publish(self.repository, area, self.signers["online-1"], NOW)

    def release(self, release: Release) -> None:
        artifact = self.work / "artifact"
        artifact.write_bytes(CONTENT[release])
        state = self.repository.load()
        self.publish(
            lambda area: staging.stage_release(area, state, [(release, artifact)], [], NOW)
        )

    def save(self, name: str) -> None:
        shutil.copytree(self.repository.path, HERE / name)

    def forge(
        self,
        name: str,
        changes: dict[str, tuple[Callable[[Targets], None], Iterable[CryptoSigner]]],
        rewrite: Callable[[dict], None] = lambda document: None,
    ) -> None:
        """Publish changed roles with exactly the given signatures and no checks."""
        state = self.repository.load()
        self.save(name)
        directory = HERE / name / "metadata"
        snapshot = state.snapshot.signed
        for role, (change, signers) in changes.items():
            signed = state.roles[role].signed
            signed.version += 1
            change(signed)
            metadata = Metadata(signed)
            for signer in signers:
                metadata.sign(signer, append=True)
            document = json.loads(serialize(metadata))
            rewrite(document)
            path = directory / f"{signed.version}.{role}.json"
            path.write_text(json.dumps(document, separators=(",", ":")))
            snapshot.meta[f"{role}.json"] = MetaFile(signed.version)
        snapshot.version += 1
        timestamp = state.timestamp.signed
        timestamp.version += 1
        timestamp.snapshot_meta = MetaFile(snapshot.version)
        for signed, file in (
            (snapshot, f"{snapshot.version}.snapshot.json"),
            (timestamp, "timestamp.json"),
        ):
            metadata = Metadata(signed)
            metadata.sign(self.signers["online-1"])
            (directory / file).write_bytes(serialize(metadata))


def unchanged(_: Targets) -> None:
    pass


def generate(work: Path) -> None:
    gen = Generator(work)
    team = alice, bob, carol = [gen.signers[name] for name in TEAM]
    profile = load_profile(work / "profile.toml")
    gen.publish(lambda area: staging.stage_new_repository(area, profile, NOW))
    gen.release(REGULAR)
    gen.save("older")
    gen.release(CRITICAL)
    gen.save("newer")

    gen.forge("stable-one-signature", {"stable": (unchanged, [alice])})
    gen.forge("stable-two-signatures", {"stable": (unchanged, [alice, carol])})

    def repeat(document: dict) -> None:
        document["signatures"] *= 2

    gen.forge("stable-repeated-signature", {"stable": (unchanged, [alice])}, repeat)
    gen.forge("priority-two-signatures", {"stable-priority": (unchanged, [alice, bob])})

    def foreign_path(signed: Targets) -> None:
        artifact = work / "artifact"
        release = Release("stable-priority", "crustd", "1.0.2", "linux-x86_64", type="CRITICAL")
        signed.targets[release.path] = release.to_target(artifact)

    gen.forge("stable-names-priority-file", {"stable": (foreign_path, team)})

    def critical_label(signed: Targets) -> None:
        (target,) = signed.targets.values()
        target.custom["release"] = {"type": "CRITICAL", "min_supported_version": "1.0.0"}

    gen.forge("stable-labelled-critical", {"stable": (critical_label, team)})

    def second_identifier(signed: Targets) -> None:
        delegations = signed.delegations
        role = delegations.roles["stable"]
        copied = delegations.keys[role.keyids[0]].to_dict()
        delegations.keys["f" * 64] = type(delegations.keys[role.keyids[0]]).from_dict(
            "f" * 64, copied
        )
        role.keyids.append("f" * 64)

    gen.forge("key-under-two-identifiers", {"targets": (second_identifier, team)})


if __name__ == "__main__":
    assert abs(datetime.now(UTC) - NOW) < timedelta(days=6), "set NOW to the current date"
    for old in HERE.iterdir():
        if old.is_dir():
            shutil.rmtree(old)
    with tempfile.TemporaryDirectory() as directory:
        generate(Path(directory))
