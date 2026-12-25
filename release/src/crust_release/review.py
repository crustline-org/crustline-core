"""What a signer sees before signing. Blind signing would defeat the threshold."""

from collections.abc import Iterator

from tuf.api.metadata import Role, Root, TargetFile, Targets

from crust_release.keys import owner_of
from crust_release.profile import CHANNELS
from crust_release.releases import DATE_FORMAT, REGULAR, parse_release
from crust_release.repository import State
from crust_release.staging import Staged, progress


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
            for name, definition in signed.roles.items():
                yield _role_line(name, definition, signed)
        elif role == "targets":
            for name, definition in signed.delegations.roles.items():
                yield f"{_role_line(name, definition, signed)}, files {', '.join(definition.paths)}"
        else:
            yield from _release_lines(role, signed, published.signed if published else None)
        yield f"  signed: {progress(staged.signatures(role))}"


def _role_line(name: str, definition: Role, delegator: Root | Targets) -> str:
    owners = ", ".join(
        f"{owner_of(delegator.get_key(keyid))} {keyid[:16]}" for keyid in definition.keyids
    )
    return f"  {name}: {definition.threshold} of {len(definition.keyids)} ({owners})"


def _release_lines(channel: str, signed: Targets, published: Targets | None) -> Iterator[str]:
    before = published.targets if published else {}
    for path in sorted(before.keys() - signed.targets.keys()):
        yield f"  - {path}"
    for path in sorted(signed.targets.keys() - before.keys()):
        yield from _target_lines(channel, signed.targets[path])


def _target_lines(channel: str, target: TargetFile) -> Iterator[str]:
    release = parse_release(channel, target)
    yield f"  + {target.path}"
    yield f"      {release.type}, {target.length} bytes, sha256 {target.hashes['sha256']}"
    if release.type != REGULAR and release.min_supported_version:
        yield (
            f"      versions below {release.min_supported_version} unsupported"
            f" after {release.enforce_after or 'publication'}"
        )
