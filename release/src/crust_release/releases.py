"""How a release is laid out in its channel.

A release consists of one file per platform and one description they share:

    stable/crustd-1.2.0-linux-x86_64
    stable/crustd-1.2.0-windows-x86_64
    stable/crustd-1.2.0.json

The metadata of the channel lists each of them with its size and hash and nothing
else, which keeps it small. The description has no signature of its own: its hash
is signed, so changing one attribute needs the full threshold again.
"""

import json
import re
from collections.abc import Mapping
from dataclasses import dataclass, field
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from tuf.api.metadata import TargetFile

from crust_release.errors import ReleaseError
from crust_release.profile import PRIORITY_SUFFIX, is_priority

REGULAR = "REGULAR"
MANDATORY = "MANDATORY"
CRITICAL = "CRITICAL"
RELEASE_TYPES = (REGULAR, MANDATORY, CRITICAL)

MAX_DESCRIPTION_BYTES = 4096

DATE_FORMAT = "%Y-%m-%dT%H:%M:%SZ"

_NUMBER = r"(?:0|[1-9]\d{0,8})"
_LABEL = rf"(?:{_NUMBER}|\d*[A-Za-z][0-9A-Za-z]*)"
_VERSION = rf"{_NUMBER}\.{_NUMBER}\.{_NUMBER}(?:-{_LABEL}(?:\.{_LABEL})*)?"
_COMPONENT = r"[a-z][a-z0-9]{0,31}"
_PLATFORM = r"[a-z]{1,16}-[a-z0-9_]{1,16}"
_FILE_NAME = re.compile(
    rf"(?P<component>{_COMPONENT})-(?P<version>{_VERSION})(?:\.json|-(?P<platform>{_PLATFORM}))",
    re.ASCII,
)


@dataclass(frozen=True)
class Release:
    """What a release description says."""

    channel: str
    component: str
    version: str
    type: str = REGULAR
    min_supported_version: str | None = None
    enforce_after: str | None = None
    min_secure_version: str | None = None

    def __post_init__(self) -> None:
        check_version(self.version)
        if not re.fullmatch(_COMPONENT, self.component):
            raise ReleaseError(f"invalid component {self.component!r}")
        for minimum in (self.min_supported_version, self.min_secure_version):
            if minimum is not None:
                check_version(minimum)
                if _precedence(minimum) > _precedence(self.version):
                    raise ReleaseError(
                        f"version {self.version} would be below its own minimum {minimum}"
                    )
        if self.enforce_after is not None:
            _check_date(self.enforce_after)
        self._check_type()

    def _check_type(self) -> None:
        if self.type not in RELEASE_TYPES:
            raise ReleaseError(f"unknown release type {self.type!r}")
        if self.type == REGULAR and is_priority(self.channel):
            raise ReleaseError(f"{self.channel} does not carry {REGULAR} releases")
        if self.type != REGULAR and not is_priority(self.channel):
            raise ReleaseError(
                f"{self.type} releases belong to {self.channel}{PRIORITY_SUFFIX}, "
                f"not to {self.channel}"
            )
        if self.type == MANDATORY and not (self.min_supported_version and self.enforce_after):
            raise ReleaseError(
                "a MANDATORY release needs --min-supported-version and --enforce-after"
            )
        if self.type == REGULAR and (self.min_supported_version or self.enforce_after):
            raise ReleaseError("a REGULAR release cannot set a minimum supported version")

    @property
    def path(self) -> str:
        return f"{self.channel}/{self.component}-{self.version}.json"

    def file_path(self, platform: str) -> str:
        if not re.fullmatch(_PLATFORM, platform):
            raise ReleaseError(f"invalid platform {platform!r}, expected e.g. linux-x86_64")
        return f"{self.channel}/{self.component}-{self.version}-{platform}"

    def to_bytes(self) -> bytes:
        """The description file. The same release always gives the same bytes."""
        release = {
            "type": self.type,
            "min_supported_version": self.min_supported_version,
            "enforce_after": self.enforce_after,
        }
        document = {
            "component": self.component,
            "version": self.version,
            "release": {name: value for name, value in release.items() if value is not None},
            "requires": (
                {"min_secure_version": self.min_secure_version} if self.min_secure_version else {}
            ),
        }
        return (json.dumps(document, indent=2) + "\n").encode()


@dataclass
class Files:
    """The metadata entries of one release."""

    description: TargetFile | None = None
    platforms: dict[str, TargetFile] = field(default_factory=dict)

    def all(self) -> list[TargetFile]:
        return [*([self.description] if self.description else []), *self.platforms.values()]


def parse_description(channel: str, path: str, content: bytes) -> Release:
    """Read a description back, refusing anything this tool would not have written."""
    try:
        document: dict[str, Any] = json.loads(content)
        release = Release(
            channel=channel,
            component=document["component"],
            version=document["version"],
            type=document["release"]["type"],
            min_supported_version=document["release"].get("min_supported_version"),
            enforce_after=document["release"].get("enforce_after"),
            min_secure_version=document["requires"].get("min_secure_version"),
        )
    except (AttributeError, KeyError, TypeError, ValueError, RecursionError) as error:
        raise ReleaseError(f"{path}: malformed release description") from error
    except ReleaseError as error:
        raise ReleaseError(f"{path}: {error}") from error
    if release.path != path:
        raise ReleaseError(f"{path} describes a different release")
    if release.to_bytes() != content:
        raise ReleaseError(f"{path}: unknown release attributes")
    return release


def releases_in(channel: str, targets: Mapping[str, TargetFile]) -> dict[str, Files]:
    """Group the files of a channel by version and check that each release is complete."""
    releases: dict[str, Files] = {}
    components: dict[str, str] = {}
    for path, target in targets.items():
        directory, _, name = path.partition("/")
        match = _FILE_NAME.fullmatch(name)
        if directory != channel or not match:
            raise ReleaseError(f"{path!r} does not belong in {channel}")
        _check_entry(target)
        version = match["version"]
        if components.setdefault(version, match["component"]) != match["component"]:
            raise ReleaseError(f"version {version} has files of different components")
        files = releases.setdefault(version, Files())
        if match["platform"]:
            files.platforms[match["platform"]] = target
        else:
            files.description = target
    for version, files in releases.items():
        if not files.description:
            raise ReleaseError(f"version {version} in {channel} has no description")
        if not files.platforms:
            raise ReleaseError(f"version {version} in {channel} has no files")
        if files.description.length > MAX_DESCRIPTION_BYTES:
            raise ReleaseError(f"{files.description.path} is larger than {MAX_DESCRIPTION_BYTES}")
    return releases


def _check_entry(target: TargetFile) -> None:
    if target.unrecognized_fields:
        raise ReleaseError(f"{target.path}: attributes belong in the release description")
    if target.hashes.keys() != {"sha256"} or not re.fullmatch(
        "[0-9a-f]{64}", target.hashes["sha256"]
    ):
        raise ReleaseError(f"{target.path}: expected exactly one SHA-256 hash")


def describe_file(path: str, file: Path) -> TargetFile:
    try:
        return TargetFile.from_file(path, str(file), ["sha256"])
    except OSError as error:
        raise ReleaseError(f"cannot read {file}: {error}") from error


def stored_name(target: TargetFile) -> str:
    """Where the file is kept, relative to `targets/`: `<channel>/<hash>.<name>`."""
    channel, name = target.path.split("/")
    return f"{channel}/{target.hashes['sha256']}.{name}"


def check_version(version: str) -> None:
    if not re.fullmatch(_VERSION, version, re.ASCII):
        raise ReleaseError(f"invalid version {version!r}, expected e.g. 1.2.3")


def _precedence(version: str) -> tuple:
    """Sort key that follows the precedence rules of Semantic Versioning."""
    numbers, _, labels = version.partition("-")
    return (
        tuple(map(int, numbers.split("."))),
        not labels,
        # Numeric labels compare as numbers and come before all others.
        [
            (0, int(label), "") if label.isdigit() else (1, 0, label)
            for label in labels.split(".")
            if label
        ],
    )


def _check_date(text: str) -> None:
    try:
        canonical = datetime.strptime(text, DATE_FORMAT).replace(tzinfo=UTC).strftime(DATE_FORMAT)
    except (TypeError, ValueError):
        canonical = None
    if canonical != text:
        raise ReleaseError(f"invalid date {text!r}, expected e.g. 2027-06-01T00:00:00Z")
