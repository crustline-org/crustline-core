"""How a release is described inside the metadata of its channel."""

import re
from dataclasses import dataclass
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

DATE_FORMAT = "%Y-%m-%dT%H:%M:%SZ"

_NUMBER = r"(?:0|[1-9]\d{0,8})"
_VERSION = re.compile(
    rf"{_NUMBER}\.{_NUMBER}\.{_NUMBER}(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?", re.ASCII
)
_COMPONENT = re.compile(r"[a-z][a-z0-9]{0,31}")
_PLATFORM = re.compile(r"[a-z]{1,16}-[a-z0-9_]{1,16}")


@dataclass(frozen=True)
class Release:
    """One file of a release: a program of one version for one platform."""

    channel: str
    component: str
    version: str
    platform: str
    type: str = REGULAR
    min_supported_version: str | None = None
    enforce_after: str | None = None

    def __post_init__(self) -> None:
        check_version(self.version)
        if not _COMPONENT.fullmatch(self.component):
            raise ReleaseError(f"invalid component {self.component!r}")
        if not _PLATFORM.fullmatch(self.platform):
            raise ReleaseError(f"invalid platform {self.platform!r}, expected e.g. linux-x86_64")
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
        if self.min_supported_version is not None:
            check_version(self.min_supported_version)
        if self.enforce_after is not None:
            _check_date(self.enforce_after)

    @property
    def path(self) -> str:
        return f"{self.channel}/{self.component}-{self.version}-{self.platform}"

    def to_custom(self) -> dict[str, Any]:
        release = {"type": self.type}
        if self.min_supported_version is not None:
            release["min_supported_version"] = self.min_supported_version
        if self.enforce_after is not None:
            release["enforce_after"] = self.enforce_after
        return {
            "component": self.component,
            "version": self.version,
            "platform": self.platform,
            "release": release,
        }

    def to_target(self, artifact: Path) -> TargetFile:
        try:
            target = TargetFile.from_file(self.path, str(artifact), ["sha256"])
        except OSError as error:
            raise ReleaseError(f"cannot read {artifact}: {error}") from error
        target.unrecognized_fields["custom"] = self.to_custom()
        return target


def parse_release(channel: str, target: TargetFile) -> Release:
    """Read a release back, refusing anything this tool would not have written."""
    custom = target.custom
    try:
        release = Release(
            channel=channel,
            component=custom["component"],
            version=custom["version"],
            platform=custom["platform"],
            type=custom["release"]["type"],
            min_supported_version=custom["release"].get("min_supported_version"),
            enforce_after=custom["release"].get("enforce_after"),
        )
    except (AttributeError, KeyError, TypeError) as error:
        raise ReleaseError(f"{target.path!r}: malformed release attributes") from error
    if target.path != release.path:
        raise ReleaseError(f"{target.path!r} does not belong here, expected {release.path!r}")
    if custom != release.to_custom() or target.unrecognized_fields.keys() != {"custom"}:
        raise ReleaseError(f"{target.path!r}: unknown release attributes")
    if target.hashes.keys() != {"sha256"} or not re.fullmatch(
        "[0-9a-f]{64}", target.hashes["sha256"]
    ):
        raise ReleaseError(f"{target.path!r}: expected exactly one SHA-256 hash")
    return release


def stored_name(target: TargetFile) -> str:
    """Where the file is kept, relative to `targets/`: `<channel>/<hash>.<name>`."""
    channel, name = target.path.split("/")
    return f"{channel}/{target.hashes['sha256']}.{name}"


def check_version(version: str) -> None:
    if not _VERSION.fullmatch(version):
        raise ReleaseError(f"invalid version {version!r}, expected e.g. 1.2.3")


def _check_date(text: str) -> None:
    try:
        canonical = datetime.strptime(text, DATE_FORMAT).replace(tzinfo=UTC).strftime(DATE_FORMAT)
    except (TypeError, ValueError):
        canonical = None
    if canonical != text:
        raise ReleaseError(f"invalid date {text!r}, expected e.g. 2027-06-01T00:00:00Z")
