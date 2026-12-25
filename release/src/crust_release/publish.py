"""Turn signed staging into the next published state, or renew the timestamp."""

import os
import shutil
import tempfile
from datetime import datetime, timedelta
from pathlib import Path

from securesystemslib.signer import CryptoSigner
from tuf.api.metadata import Metadata, MetaFile, Root, Snapshot, Timestamp

from crust_release.errors import ReleaseError
from crust_release.releases import stored_name
from crust_release.repository import (
    Repository,
    metadata_file_name,
    serialize,
    write_atomically,
)
from crust_release.staging import Staging, check_size, expires_after
from crust_release.verify import verify_repository

# A daily refresh renews the snapshot too once it gets this close to its end.
SNAPSHOT_RENEWAL = timedelta(days=30)


def publish(
    repository: Repository, staging: Staging, signer: CryptoSigner, now: datetime
) -> list[str]:
    """Publish the staged roles and return the files a client can now verify."""
    staged = staging.load(repository, now)
    problems = staged.missing_signatures()
    if problems:
        raise ReleaseError("not enough signatures: " + "; ".join(problems))

    state = staged.state
    root = staged.root.signed
    snapshot = _next_snapshot(state.snapshot.signed if state else None, root, now)
    for role, metadata in staged.roles.items():
        if role != "root":
            snapshot.meta[f"{role}.json"] = MetaFile(metadata.signed.version)
    timestamp = _next_timestamp(state.timestamp.signed if state else None, snapshot, root, now)

    files = {role: metadata for role, metadata in staged.roles.items()}
    files["snapshot"] = _sign_online("snapshot", snapshot, root, signer)
    files["timestamp"] = _sign_online("timestamp", timestamp, root, signer)
    artifacts = {
        stored_name(target): staging.artifact_path(target) for target in staged.new_targets()
    }
    paths = _release(repository, files, artifacts)
    staging.remove()
    return paths


def refresh(repository: Repository, signer: CryptoSigner, now: datetime) -> Timestamp:
    """Sign a new timestamp, and a new snapshot if the current one ends soon."""
    state = repository.load()
    root = state.root.signed
    files = {}
    snapshot = state.snapshot.signed
    if snapshot.expires - now < SNAPSHOT_RENEWAL:
        snapshot = _next_snapshot(snapshot, root, now)
        files["snapshot"] = _sign_online("snapshot", snapshot, root, signer)
    timestamp = _next_timestamp(state.timestamp.signed, snapshot, root, now)
    files["timestamp"] = _sign_online("timestamp", timestamp, root, signer)
    _release(repository, files, {})
    return timestamp


def _next_snapshot(current: Snapshot | None, root: Root, now: datetime) -> Snapshot:
    return Snapshot(
        version=current.version + 1 if current else 1,
        expires=expires_after(root.roles["snapshot"], now),
        meta=dict(current.meta) if current else {},
    )


def _next_timestamp(
    current: Timestamp | None, snapshot: Snapshot, root: Root, now: datetime
) -> Timestamp:
    return Timestamp(
        version=current.version + 1 if current else 1,
        expires=expires_after(root.roles["timestamp"], now),
        snapshot_meta=MetaFile(snapshot.version),
    )


def _sign_online(role: str, signed: object, root: Root, signer: CryptoSigner) -> Metadata:
    if signer.public_key.keyid not in root.roles[role].keyids:
        raise ReleaseError(f"this key is not allowed to sign {role}")
    metadata = Metadata(signed)
    metadata.sign(signer)
    check_size(role, metadata, root.roles[role].keyids)
    return metadata


def _release(
    repository: Repository, files: dict[str, Metadata], artifacts: dict[str, Path]
) -> list[str]:
    """Verify the next state as a client would, then make it visible at once."""
    metadata = {
        metadata_file_name(role, document.signed.version): serialize(document)
        for role, document in files.items()
    }
    repository.path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=repository.path.parent, prefix=".candidate-") as name:
        candidate = Repository(Path(name) / "repository")
        if repository.exists():
            shutil.copytree(repository.path, candidate.path, copy_function=_link_or_copy)
        _write(candidate, metadata, artifacts)
        first_root = (candidate.metadata_dir / "1.root.json").read_bytes()
        paths = verify_repository(candidate, first_root)
    _write(repository, metadata, artifacts)
    return paths


def _write(repository: Repository, metadata: dict[str, bytes], artifacts: dict[str, Path]) -> None:
    for name, source in artifacts.items():
        write_atomically(repository.targets_dir / name, source.read_bytes())
    # Clients start from timestamp.json, so it has to appear after what it leads to.
    for name in sorted(metadata, key=lambda name: name == "timestamp.json"):
        write_atomically(repository.metadata_dir / name, metadata[name])


def _link_or_copy(source: str, destination: str) -> None:
    try:
        os.link(source, destination)
    except OSError:
        shutil.copy2(source, destination)
