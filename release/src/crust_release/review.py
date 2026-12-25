"""What a signer sees before signing. Blind signing would defeat the threshold."""

from collections.abc import Iterator

from tuf.api.metadata import Metadata, Role, Root, Targets

from crust_release.keys import owner_of
from crust_release.profile import CHANNELS
from crust_release.releases import DATE_FORMAT, Release, releases_in
from crust_release.repository import State
from crust_release.staging import EXPIRY_FIELD, Staged


def describe_staged(staged: Staged) -> str:
    return "\n".join(_staged_lines(staged))


def describe_state(state: State) -> str:
    lines = [f"RepoID {state.repo_id}"]
    for role, metadata in state.roles.items():
        signed = metadata.signed
        lines.append(f"{role}: version {signed.version}, expires {signed.expires:{DATE_FORMAT}}")
        if role in CHANNELS:
            lines += [f"    {path}" for path in sorted(signed.targets)]
    return "\n".join(lines)


def _staged_lines(staged: Staged) -> Iterator[str]:
    for role, metadata in staged.roles.items():
        published = staged.published(role)
        signed = metadata.signed
        change = f"version {published.signed.version} -> " if published else "new, version "
        yield f"{role}: {change}{signed.version}, expires {signed.expires:{DATE_FORMAT}}"
        if role == "root":
            yield from _role_changes(signed, signed.roles, published)
        elif role == "targets":
            yield from _role_changes(signed, signed.delegations.roles, published)
        else:
            yield from _release_lines(staged, role)
        yield f"  signed: {staged.progress(role)}"


def _role_changes(
    delegator: Root | Targets, roles: dict[str, Role], published: Metadata | None
) -> Iterator[str]:
    """Who may sign each role, and what is different from the published version."""
    for name, role in roles.items():
        yield _role_line(name, role, delegator)
        before = published.signed.get_delegated_role(name) if published else role
        for keyid in before.keyids:
            if keyid not in role.keyids:
                yield f"    - {owner_of(published.signed.get_key(keyid))} {keyid[:16]}"
        for keyid in role.keyids:
            if keyid not in before.keyids:
                yield f"    + {owner_of(delegator.get_key(keyid))} {keyid[:16]}"
        old, new = (f"{r.threshold} of {len(r.keyids)}" for r in (before, role))
        if old != new:
            yield f"    signatures needed: {old} -> {new}"
        old, new = (r.unrecognized_fields.get(EXPIRY_FIELD) for r in (before, role))
        if old != new:
            yield f"    lifetime in days: {old} -> {new}"


def _role_line(name: str, definition: Role, delegator: Root | Targets) -> str:
    owners = ", ".join(
        f"{owner_of(delegator.get_key(keyid))} {keyid[:16]}" for keyid in definition.keyids
    )
    paths = getattr(definition, "paths", None)
    files = f", files {', '.join(paths)}" if paths else ""
    return f"  {name}: {definition.threshold} of {len(definition.keyids)} ({owners}){files}"


def _release_lines(staged: Staged, channel: str) -> Iterator[str]:
    published = staged.published(channel)
    before = published.signed.targets if published else {}
    signed = staged.roles[channel].signed
    for path in sorted(before.keys() - signed.targets.keys()):
        yield f"  - {path}"
    for files in releases_in(channel, signed.targets).values():
        if files.description.path in before:
            continue
        yield from _description_lines(staged.releases[files.description.path])
        for target in files.all():
            yield f"  + {target.path}"
            yield f"      {target.length} bytes, sha256 {target.hashes['sha256']}"


def _description_lines(release: Release) -> Iterator[str]:
    yield f"  {release.component} {release.version}, {release.type}"
    if release.min_supported_version:
        yield (
            f"      versions below {release.min_supported_version} unsupported"
            f" after {release.enforce_after or 'publication'}"
        )
    if release.min_secure_version:
        yield f"      versions below {release.min_secure_version} declared insecure"
