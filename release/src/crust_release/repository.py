"""The published repository: a directory that any static file server can offer.

```text
<repository>/metadata/<version>.<role>.json, timestamp.json
<repository>/targets/<channel>/<sha256>.<file name>
```
"""

import hashlib
import os
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

from tuf.api.exceptions import RepositoryError
from tuf.api.metadata import Metadata, Root, Snapshot, Targets, Timestamp
from tuf.api.serialization import DeserializationError
from tuf.api.serialization.json import JSONSerializer

from crust_release.errors import ReleaseError

# Some networks stall a connection after a small amount of data. Metadata has to
# get through even where a release file does not.
MAX_METADATA_BYTES = 8192


@dataclass
class State:
    """The current metadata, verified from the first root onwards."""

    first_root: bytes
    root: Metadata[Root]
    timestamp: Metadata[Timestamp]
    snapshot: Metadata[Snapshot]
    targets: Metadata[Targets]
    channels: dict[str, Metadata[Targets]] = field(default_factory=dict)

    @property
    def repo_id(self) -> str:
        return hashlib.sha256(self.first_root).hexdigest()

    @property
    def roles(self) -> dict[str, Metadata]:
        return {
            "root": self.root,
            "targets": self.targets,
            **self.channels,
            "snapshot": self.snapshot,
            "timestamp": self.timestamp,
        }


class Repository:
    def __init__(self, path: Path):
        self.path = path

    @property
    def metadata_dir(self) -> Path:
        return self.path / "metadata"

    @property
    def targets_dir(self) -> Path:
        return self.path / "targets"

    def exists(self) -> bool:
        return (self.metadata_dir / "timestamp.json").exists()

    def load(self) -> State:
        """Load the current state and check every signature and version in it."""
        if not self.exists():
            raise ReleaseError(f"{self.path} is not a published repository")
        try:
            return self._load()
        except RepositoryError as error:
            raise ReleaseError(f"{self.path}: {error}") from error

    def _load(self) -> State:
        first_root = _read(self.metadata_dir / "1.root.json")
        root: Metadata[Root] = parse_metadata(first_root, Root, "1.root.json")
        root.verify_delegate("root", root)
        while (path := self._versioned("root", root.signed.version + 1)).exists():
            newer = read_metadata(path, Root)
            root.verify_delegate("root", newer)
            newer.verify_delegate("root", newer)
            _expect_version(newer, root.signed.version + 1, "root")
            root = newer

        timestamp = read_metadata(self.metadata_dir / "timestamp.json", Timestamp)
        root.verify_delegate("timestamp", timestamp)
        snapshot = self._pinned("snapshot", timestamp.signed.snapshot_meta.version, Snapshot)
        root.verify_delegate("snapshot", snapshot)
        versions = {name: meta.version for name, meta in snapshot.signed.meta.items()}
        if "targets.json" not in versions:
            raise ReleaseError("the snapshot does not list targets.json")
        targets = self._pinned("targets", versions["targets.json"], Targets)
        root.verify_delegate("targets", targets)

        state = State(first_root, root, timestamp, snapshot, targets)
        delegations = targets.signed.delegations
        for channel in delegations.roles if delegations and delegations.roles else {}:
            if f"{channel}.json" not in versions:
                raise ReleaseError(f"the snapshot does not list {channel}.json")
            metadata = self._pinned(channel, versions[f"{channel}.json"], Targets)
            targets.verify_delegate(channel, metadata)
            state.channels[channel] = metadata
        return state

    def _pinned(self, role: str, version: int, expected: type) -> Metadata:
        metadata = read_metadata(self._versioned(role, version), expected)
        _expect_version(metadata, version, role)
        return metadata

    def _versioned(self, role: str, version: int) -> Path:
        return self.metadata_dir / f"{version}.{role}.json"


def metadata_file_name(role: str, version: int) -> str:
    return "timestamp.json" if role == "timestamp" else f"{version}.{role}.json"


def parse_metadata(data: bytes, expected: type, name: str) -> Metadata:
    try:
        metadata = Metadata.from_bytes(data)
    except DeserializationError as error:
        raise ReleaseError(f"{name}: malformed metadata") from error
    if not isinstance(metadata.signed, expected):
        raise ReleaseError(f"{name}: unexpected metadata type {metadata.signed.type!r}")
    return metadata


def read_metadata(path: Path, expected: type) -> Metadata:
    return parse_metadata(_read(path), expected, path.name)


def serialize(metadata: Metadata) -> bytes:
    return metadata.to_bytes(JSONSerializer(compact=True))


def write_atomically(path: Path, data: bytes) -> None:
    """Replace `path` so that a reader sees either the old or the new content."""
    path.parent.mkdir(parents=True, exist_ok=True)
    descriptor, temporary = tempfile.mkstemp(dir=path.parent, prefix=".tmp-")
    try:
        with os.fdopen(descriptor, "wb") as file:
            file.write(data)
            file.flush()
            os.fsync(file.fileno())
        os.chmod(temporary, 0o644)
        os.replace(temporary, path)
    except BaseException:
        os.unlink(temporary)
        raise


def _read(path: Path) -> bytes:
    try:
        return path.read_bytes()
    except OSError as error:
        raise ReleaseError(f"cannot read {path}: {error.strerror}") from error


def _expect_version(metadata: Metadata, version: int, role: str) -> None:
    if metadata.signed.version != version:
        raise ReleaseError(f"{role}: expected version {version}, found {metadata.signed.version}")
