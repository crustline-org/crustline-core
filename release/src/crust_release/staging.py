"""Work in progress: metadata that waits for the signatures of several people.

A staging directory is passed between machines by any means. Nothing in it is
trusted: it is checked again before every review, signature and publication.
"""

import hashlib
import shutil
from collections.abc import Iterable
from dataclasses import dataclass, field
from datetime import datetime, timedelta
from pathlib import Path

from securesystemslib.exceptions import UnverifiedSignatureError
from securesystemslib.signer import Key, Signer
from tuf.api.exceptions import UnsignedMetadataError
from tuf.api.metadata import (
    DelegatedRole,
    Delegations,
    Metadata,
    Role,
    Root,
    TargetFile,
    Targets,
    VerificationResult,
)

from crust_release.errors import ReleaseError
from crust_release.keys import check_key, describe_error, owner_of
from crust_release.profile import (
    CHANNELS,
    ONLINE_ROLES,
    TOP_LEVEL_ROLES,
    Profile,
    channel_family,
    channel_path,
)
from crust_release.releases import (
    Release,
    describe_file,
    parse_description,
    releases_in,
    stored_name,
)
from crust_release.repository import (
    MAX_METADATA_BYTES,
    Repository,
    State,
    read_metadata,
    serialize,
    write_atomically,
)

# The lifetime of a role is kept next to its threshold, inside signed metadata,
# so that nobody needs the original profile to publish later versions.
EXPIRY_FIELD = "x-crustline-expires-days"

# Room left for one signature when the size of unsigned metadata is checked.
SIGNATURE_BYTES = 256


@dataclass
class Staged:
    """Checked content of a staging directory, together with what it builds on."""

    state: State | None
    roles: dict[str, Metadata]
    # Descriptions of the releases that are new in this staging, by path.
    releases: dict[str, Release] = field(default_factory=dict)

    @property
    def root(self) -> Metadata[Root]:
        """The root that applies once the staged roles are published."""
        return self.roles.get("root") or self.published("root")

    @property
    def targets(self) -> Metadata[Targets]:
        return self.roles.get("targets") or self.published("targets")

    def published(self, role: str) -> Metadata | None:
        return self.state.roles.get(role) if self.state else None

    def delegator(self, role: str) -> Root | Targets:
        return self.root.signed if role in TOP_LEVEL_ROLES else self.targets.signed

    def definition(self, role: str) -> Role:
        return self.delegator(role).get_delegated_role(role)

    def signers(self, role: str) -> dict[str, Key]:
        """Everyone whose signature under a staged role counts for something."""
        return {
            keyid: delegator.get_key(keyid)
            for delegator in self._delegators(role)
            for keyid in delegator.get_delegated_role(role).keyids
        }

    def _delegators(self, role: str) -> list[Root | Targets]:
        """Who has to agree. Both the previous and the new keys approve a new root."""
        delegators = [self.delegator(role)]
        if role == "root" and self.state:
            delegators.insert(0, self.state.root.signed)
        return delegators

    def signatures(self, role: str) -> list[VerificationResult]:
        metadata = self.roles[role]
        return [
            delegator.get_verification_result(role, metadata.signed_bytes, metadata.signatures)
            for delegator in self._delegators(role)
        ]

    def progress(self, role: str) -> str:
        results = self.signatures(role)
        if len(results) == 1:
            return progress(results[0])
        previous, new = results
        return f"previous keys: {progress(previous)}, new keys: {progress(new)}"

    def missing_signatures(self) -> list[str]:
        return [
            f"{role} has {self.progress(role)}"
            for role in self.roles
            if not all(result.verified for result in self.signatures(role))
        ]

    def new_targets(self) -> Iterable[TargetFile]:
        for role, metadata in self.roles.items():
            if role in CHANNELS:
                published = self.published(role)
                known = published.signed.targets if published else {}
                for path, target in metadata.signed.targets.items():
                    if path not in known:
                        yield target


def progress(result: VerificationResult) -> str:
    names = ", ".join(sorted(owner_of(key) for key in result.signed.values())) or "nobody yet"
    return f"{len(result.signed)} of {result.threshold} signatures ({names})"


def expires_after(role: Role, now: datetime) -> datetime:
    days = role.unrecognized_fields.get(EXPIRY_FIELD)
    if not isinstance(days, int) or isinstance(days, bool) or days < 1:
        raise ReleaseError("a role has no valid lifetime in the metadata")
    return now.replace(microsecond=0) + timedelta(days=days)


class Staging:
    def __init__(self, path: Path):
        self.path = path

    def _metadata_path(self, role: str) -> Path:
        return self.path / "metadata" / f"{role}.json"

    def artifact_path(self, target: TargetFile) -> Path:
        return self.path / "targets" / stored_name(target)

    def exists(self) -> bool:
        return self.path.exists()

    def write(self, role: str, metadata: Metadata) -> None:
        write_atomically(self._metadata_path(role), serialize(metadata))

    def remove(self) -> None:
        shutil.rmtree(self.path)

    def load(self, repository: Repository, now: datetime) -> Staged:
        """Load the staged metadata and check everything except the thresholds."""
        directory = self.path / "metadata"
        if not directory.is_dir():
            raise ReleaseError(f"nothing is staged in {self.path}")
        state = repository.load() if repository.exists() else None
        allowed = ("root", "targets", *CHANNELS)
        found = {path.name.removesuffix(".json") for path in directory.iterdir()}
        unexpected = found - set(allowed)
        if unexpected:
            raise ReleaseError(f"unexpected staged role: {sorted(unexpected)}")
        if not state and not {"root", "targets"} <= found:
            raise ReleaseError("a new repository needs both root and targets")
        if not found:
            raise ReleaseError(f"nothing is staged in {self.path}")

        roles = {
            role: read_metadata(self._metadata_path(role), Root if role == "root" else Targets)
            for role in allowed
            if role in found
        }
        staged = Staged(state, roles)
        _check_delegations(staged)
        for role, metadata in roles.items():
            _check_common(staged, role, metadata, now)
            if role in CHANNELS:
                _check_channel(staged, role, metadata.signed)
        for target in staged.new_targets():
            self._check_artifact(target)
            if target.path.endswith(".json"):
                channel = target.path.split("/")[0]
                content = self.artifact_path(target).read_bytes()
                staged.releases[target.path] = parse_description(channel, target.path, content)
        return staged

    def _check_artifact(self, target: TargetFile) -> None:
        length, digest = measure(self.artifact_path(target), target.path)
        if (length, digest) != (target.length, target.hashes["sha256"]):
            raise ReleaseError(f"the staged file of {target.path} differs from its metadata")


def measure(path: Path, name: str) -> tuple[int, str]:
    try:
        with path.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
            return file.tell(), digest
    except OSError as error:
        raise ReleaseError(f"cannot read the file of {name}: {error.strerror}") from error


def _check_delegations(staged: Staged) -> None:
    """Check who may sign what, and that what stays published remains valid."""
    root = staged.root.signed
    if not root.consistent_snapshot or root.unrecognized_fields:
        raise ReleaseError("root: unexpected settings")
    for role in ONLINE_ROLES:
        if root.roles[role].threshold != 1:
            raise ReleaseError(f"{role}: the threshold of an online role must be 1")
    targets = staged.targets.signed
    delegations = targets.delegations
    if targets.targets or not delegations or not delegations.roles:
        raise ReleaseError("targets: must delegate to channels and list no files itself")
    channels = staged.state.channels if staged.state else staged.roles.keys() - {"root", "targets"}
    if delegations.roles.keys() != set(channels):
        raise ReleaseError("targets: the delegated channels do not match the existing ones")
    for role, keys in (("root", root.keys), ("targets", delegations.keys)):
        for key in keys.values():
            check_key(key, role)
    for name, role in delegations.roles.items():
        if name not in CHANNELS or role.paths != [channel_path(name)] or not role.terminating:
            raise ReleaseError(f"targets: invalid delegation {name!r}")
    for name in ("targets", *channels):
        if name not in staged.roles and not _is_signed(staged, name):
            raise ReleaseError(f"{name}: needs a new version signed by its new keys")


def _is_signed(staged: Staged, role: str) -> bool:
    """Whether a published role keeps enough signatures under the staged keys."""
    metadata = staged.published(role)
    result = staged.delegator(role).get_verification_result(
        role, metadata.signed_bytes, metadata.signatures
    )
    return result.verified


def _check_common(staged: Staged, role: str, metadata: Metadata, now: datetime) -> None:
    published = staged.published(role)
    if staged.state and not published:
        raise ReleaseError(f"{role} is not a channel of this repository")
    expected = published.signed.version + 1 if published else 1
    if metadata.signed.version != expected:
        raise ReleaseError(
            f"{role}: staged version {metadata.signed.version} does not follow the published "
            f"state, expected version {expected}"
        )
    definition = staged.definition(role)
    if definition.threshold > len(definition.keyids):
        raise ReleaseError(f"{role}: the threshold exceeds the number of keys")
    if not now < metadata.signed.expires <= expires_after(definition, now):
        raise ReleaseError(f"{role}: unexpected expiry date {metadata.signed.expires}")
    if metadata.signed.unrecognized_fields or metadata.unrecognized_fields:
        raise ReleaseError(f"{role}: unknown fields")
    check_size(role, metadata, staged.signers(role))


def _check_channel(staged: Staged, channel: str, signed: Targets) -> None:
    if signed.delegations:
        raise ReleaseError(f"{channel}: a channel cannot delegate further")
    published = staged.published(channel)
    known = published.signed.targets if published else {}
    versions_before = releases_in(channel, known)
    for version, files in releases_in(channel, signed.targets).items():
        if version in versions_before and files != versions_before[version]:
            raise ReleaseError(f"version {version} is already published with different files")
    for path, target in signed.targets.items():
        if path in known and known[path] != target:
            raise ReleaseError(f"{path} is already published with different content")


def check_size(role: str, metadata: Metadata, signers: Iterable[str]) -> None:
    unsigned = [keyid for keyid in signers if keyid not in metadata.signatures]
    size = len(serialize(metadata)) + SIGNATURE_BYTES * len(unsigned)
    if size > MAX_METADATA_BYTES:
        raise ReleaseError(
            f"{role}: metadata would take up to {size} bytes, the limit is {MAX_METADATA_BYTES}. "
            "Remove an old release with --drop"
        )


def _root_from(profile: Profile) -> Root:
    root = Root(consistent_snapshot=True)
    for name, role in profile.roles.items():
        for key in role.keys:
            root.add_key(key, name)
        root.roles[name].threshold = role.threshold
        root.roles[name].unrecognized_fields[EXPIRY_FIELD] = role.expires_days
    return root


def _targets_from(profile: Profile) -> Targets:
    keys: dict[str, Key] = {}
    channels: dict[str, DelegatedRole] = {}
    for name, role in profile.channels.items():
        keys |= {key.keyid: key for key in role.keys}
        channels[name] = DelegatedRole(
            name,
            [key.keyid for key in role.keys],
            role.threshold,
            terminating=True,
            paths=[channel_path(name)],
            unrecognized_fields={EXPIRY_FIELD: role.expires_days},
        )
    return Targets(delegations=Delegations(keys, channels))


def _stage(
    staging: Staging, state: State | None, roles: dict[str, Root | Targets], now: datetime
) -> None:
    """Date the given roles, check that they stay small enough, and write them."""
    staged = Staged(state, {role: Metadata(signed) for role, signed in roles.items()})
    for role, metadata in staged.roles.items():
        published = staged.published(role)
        metadata.signed.version = published.signed.version + 1 if published else 1
        metadata.signed.expires = expires_after(staged.definition(role), now)
    for role, metadata in staged.roles.items():
        check_size(role, metadata, staged.signers(role))
    for role, metadata in staged.roles.items():
        staging.write(role, metadata)


def stage_new_repository(staging: Staging, profile: Profile, now: datetime) -> None:
    channels = {name: Targets() for name in profile.channels}
    roles = {"root": _root_from(profile), "targets": _targets_from(profile), **channels}
    _stage(staging, None, roles, now)


def stage_key_change(staging: Staging, state: State, profile: Profile, now: datetime) -> None:
    """Stage what has to be signed again for the keys and thresholds of a profile."""
    if profile.channels.keys() != state.channels.keys():
        raise ReleaseError("the profile must have the same channels as the repository")
    root, targets = _root_from(profile), _targets_from(profile)
    roles: dict[str, Root | Targets] = {}
    if (root.keys, root.roles) != (state.root.signed.keys, state.root.signed.roles):
        roles["root"] = root
    if targets.delegations != state.targets.signed.delegations:
        roles["targets"] = targets
    if not roles:
        raise ReleaseError("the profile changes nothing")

    # What the new keys have not signed enough of yet gets a new version.
    after = Staged(state, {role: Metadata(signed) for role, signed in roles.items()})
    for role in ("targets", *state.channels):
        if role not in roles and not _is_signed(after, role):
            roles[role] = _copy(state.roles[role].signed)
    _stage(staging, state, roles, now)


def stage_renewal(staging: Staging, state: State, roles: Iterable[str], now: datetime) -> None:
    """Stage new versions that differ only in their expiry date."""
    unknown = set(roles) - {"root", "targets", *state.channels}
    if unknown:
        raise ReleaseError(f"not a role of this repository: {', '.join(sorted(unknown))}")
    _stage(staging, state, {role: _copy(state.roles[role].signed) for role in roles}, now)


def _copy(signed: Root | Targets) -> Root | Targets:
    return type(signed).from_dict(signed.to_dict())


def stage_release(
    staging: Staging,
    state: State,
    release: Release,
    artifacts: dict[str, Path],
    drop: list[str],
    now: datetime,
) -> None:
    """Stage a release with one file per platform, optionally dropping old versions."""
    channel = release.channel
    if channel not in state.channels:
        raise ReleaseError(f"{channel} is not a channel of this repository")
    for name in channel_family(channel):
        if name in state.channels and release.version in releases_in(
            name, state.channels[name].signed.targets
        ):
            raise ReleaseError(f"version {release.version} is already published in {name}")

    signed = Targets.from_dict(state.channels[channel].signed.to_dict())
    published = releases_in(channel, signed.targets)
    for old in drop:
        if old not in published:
            raise ReleaseError(f"version {old} is not published in {channel}")
        for target in published.pop(old).all():
            del signed.targets[target.path]

    added = []
    for platform, file in artifacts.items():
        target = describe_file(release.file_path(platform), file)
        signed.targets[target.path] = target
        added.append((target, file))
    description = release.to_bytes()
    description_target = TargetFile.from_data(release.path, description, ["sha256"])
    signed.targets[release.path] = description_target
    releases_in(channel, signed.targets)

    _stage(staging, state, {channel: signed}, now)
    write_atomically(staging.artifact_path(description_target), description)
    for target, file in added:
        shutil.copyfile(file, staging.artifact_path(target))


def sign(staging: Staging, staged: Staged, signer: Signer) -> list[str]:
    """Sign every staged role the key belongs to, and return their names."""
    keyid = signer.public_key.keyid
    roles = [role for role in staged.roles if keyid in staged.signers(role)]
    if not roles:
        raise ReleaseError("this key is not allowed to sign any of the staged roles")
    # All of them first, so that a token which fails halfway leaves nothing behind.
    for role in roles:
        add_signature(staged.roles[role], signer)
    for role in roles:
        staging.write(role, staged.roles[role])
    return roles


def add_signature(metadata: Metadata, signer: Signer) -> None:
    try:
        metadata.sign(signer, append=True)
    except UnsignedMetadataError as error:
        reason = describe_error(error.__cause__ or error)
        raise ReleaseError(f"the key did not sign: {reason}") from error


def merge(staging: Staging, staged: Staged, other: Staged) -> int:
    """Take over signatures another person made on a copy of the same staging."""
    if staged.roles.keys() != other.roles.keys():
        raise ReleaseError("the other staging directory differs: it has different roles")
    for role, metadata in staged.roles.items():
        if metadata.signed_bytes != other.roles[role].signed_bytes:
            raise ReleaseError(f"{role} differs between the two staging directories")
    added = 0
    for role, metadata in staged.roles.items():
        for keyid, signature in other.roles[role].signatures.items():
            if keyid in metadata.signatures:
                continue
            key = staged.signers(role).get(keyid)
            if not key:
                raise ReleaseError(f"{role}: signature by a key outside the role")
            try:
                key.verify_signature(signature, metadata.signed_bytes)
            except UnverifiedSignatureError as error:
                raise ReleaseError(f"{role}: invalid signature by {owner_of(key)}") from error
            metadata.signatures[keyid] = signature
            added += 1
    for role, metadata in staged.roles.items():
        staging.write(role, metadata)
    return added
