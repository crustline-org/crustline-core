"""The repository profile: who holds which role, and how many of them must sign."""

import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from securesystemslib.signer import Key

from crust_release.errors import ReleaseError
from crust_release.keys import check_owner_name, load_public_key

TOP_LEVEL_ROLES = ("root", "targets", "snapshot", "timestamp")
ONLINE_ROLES = ("snapshot", "timestamp")

PRIORITY_SUFFIX = "-priority"
CHANNELS = ("stable", "stable-priority")


@dataclass(frozen=True)
class RoleProfile:
    keys: tuple[Key, ...]
    threshold: int
    expires_days: int


@dataclass(frozen=True)
class Profile:
    roles: dict[str, RoleProfile]
    channels: dict[str, RoleProfile]


def channel_path(channel: str) -> str:
    """The only directory a channel role may name files in."""
    return f"{channel}/*"


def is_priority(channel: str) -> bool:
    return channel.endswith(PRIORITY_SUFFIX)


def channel_family(channel: str) -> tuple[str, ...]:
    """The channel and its priority counterpart, which share version numbers."""
    base = channel.removesuffix(PRIORITY_SUFFIX)
    return (base, base + PRIORITY_SUFFIX)


def load_profile(path: Path) -> Profile:
    try:
        document = tomllib.loads(path.read_text())
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        raise ReleaseError(f"cannot read profile {path}: {error}") from error

    _check_fields(document, {"keys", "roles", "channels"}, "profile")
    keys = _load_keys(_table(document, "keys"), path.parent)
    roles = _table(document, "roles")
    channels = _table(document, "channels")
    _check_fields(roles, set(TOP_LEVEL_ROLES), "roles")
    unknown = channels.keys() - set(CHANNELS)
    if unknown:
        raise ReleaseError(f"unknown channel in the profile: {', '.join(sorted(unknown))}")

    profile = Profile(
        roles={name: _role(name, roles[name], keys) for name in TOP_LEVEL_ROLES},
        channels={name: _role(name, table, keys) for name, table in channels.items()},
    )
    for name in ONLINE_ROLES:
        if profile.roles[name].threshold != 1:
            raise ReleaseError(f"{name}: the threshold of an online role must be 1")
    return profile


def _load_keys(table: dict[str, Any], base: Path) -> dict[str, Key]:
    keys: dict[str, Key] = {}
    owners: dict[str, str] = {}
    for owner, file in table.items():
        check_owner_name(owner)
        if not isinstance(file, str):
            raise ReleaseError(f"keys.{owner}: expected a file name")
        key = load_public_key(base / file, owner)
        if key.keyid in owners:
            raise ReleaseError(f"{owners[key.keyid]} and {owner} have the same key")
        owners[key.keyid] = owner
        keys[owner] = key
    return keys


def _role(name: str, table: Any, keys: dict[str, Key]) -> RoleProfile:
    if not isinstance(table, dict):
        raise ReleaseError(f"{name}: expected a table")
    _check_fields(table, {"keys", "threshold", "expires_days"}, name)
    owners = table["keys"]
    if not isinstance(owners, list) or not all(isinstance(owner, str) for owner in owners):
        raise ReleaseError(f"{name}: keys must be a list of names")
    if len(set(owners)) != len(owners):
        raise ReleaseError(f"{name}: a key is repeated")
    missing = [owner for owner in owners if owner not in keys]
    if missing:
        raise ReleaseError(f"{name}: no key is defined for {', '.join(missing)}")
    threshold = _positive(name, table, "threshold")
    if threshold > len(owners):
        raise ReleaseError(f"{name}: threshold {threshold} exceeds the {len(owners)} keys")
    return RoleProfile(
        keys=tuple(keys[owner] for owner in owners),
        threshold=threshold,
        expires_days=_positive(name, table, "expires_days"),
    )


def _positive(role: str, table: dict[str, Any], field: str) -> int:
    value = table[field]
    # In Python, `True` is an integer equal to one.
    if not isinstance(value, int) or isinstance(value, bool) or value < 1:
        raise ReleaseError(f"{role}: {field} must be a whole number above zero")
    return value


def _table(document: dict[str, Any], name: str) -> dict[str, Any]:
    if not isinstance(document[name], dict):
        raise ReleaseError(f"{name}: expected a table")
    return document[name]


def _check_fields(table: dict[str, Any], expected: set[str], where: str) -> None:
    unknown = table.keys() - expected
    if unknown:
        raise ReleaseError(f"{where}: unknown field {', '.join(sorted(unknown))}")
    missing = expected - table.keys()
    if missing:
        raise ReleaseError(f"{where}: missing {', '.join(sorted(missing))}")
