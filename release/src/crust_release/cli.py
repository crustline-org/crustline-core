"""Command line of `crust-release`."""

import argparse
import sys
from collections.abc import Sequence
from datetime import UTC, datetime
from pathlib import Path

from crust_release import approve, publish, staging
from crust_release.errors import ReleaseError
from crust_release.keys import (
    ALGORITHMS,
    create_file_key,
    create_test_key,
    create_tpm_key,
    delete_tpm_key,
    import_public_key,
    load_signer,
)
from crust_release.profile import load_profile
from crust_release.releases import REGULAR, RELEASE_TYPES, Release
from crust_release.repository import Repository
from crust_release.review import describe_staged, describe_state
from crust_release.staging import Staged, Staging
from crust_release.verify import verify_repository


def main(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    try:
        args.command(args)
    except ReleaseError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


def _test_key(args: argparse.Namespace) -> None:
    path = create_test_key(args.name, args.out, args.algorithm)
    print(f"Test key written to {path}. Do not use it for real releases.")


def _tpm_key(args: argparse.Namespace) -> None:
    path = create_tpm_key(args.name, args.out, pin=not args.no_pin)
    print(f"Key created in the TPM. Sign with --key tpm:{args.name}")
    print(f"Public key written to {path}")


def _delete_tpm_key(args: argparse.Namespace) -> None:
    print("The key cannot be restored. If a published repository relies on it, replace it first.")
    try:
        answer = input(f"Type {args.name} to delete the key tpm:{args.name}: ")
    except EOFError:
        answer = ""
    if answer.strip() != args.name:
        raise ReleaseError("not deleted")
    delete_tpm_key(args.name)
    print(f"Deleted: tpm:{args.name}")


def _file_key(args: argparse.Namespace) -> None:
    path = create_file_key(args.name, args.out, args.private)
    print(f"Encrypted private key written to {path}")


def _import_key(args: argparse.Namespace) -> None:
    path = import_public_key(args.name, args.out, args.key)
    print(f"Public key written to {path}. The private key stays where it is.")


def _init(args: argparse.Namespace) -> None:
    if Repository(args.repo).exists():
        raise ReleaseError(f"{args.repo} already holds a repository")
    target = _empty_staging(args)
    staging.stage_new_repository(target, load_profile(args.profile), _now())
    _print_review(args)


def _add_release(args: argparse.Namespace) -> None:
    target = _empty_staging(args)
    state = Repository(args.repo).load()
    release = Release(
        channel=args.channel,
        component=args.component,
        version=args.version,
        type=args.type,
        min_supported_version=args.min_supported_version,
        enforce_after=args.enforce_after,
        min_secure_version=args.min_secure_version,
    )
    artifacts: dict[str, Path] = {}
    for platform, file in map(_pair, args.artifact):
        if platform in artifacts:
            raise ReleaseError(f"{platform} is given twice")
        artifacts[platform] = Path(file)
    staging.stage_release(target, state, release, artifacts, args.drop, _now())
    _print_review(args)


def _change_keys(args: argparse.Namespace) -> None:
    target = _empty_staging(args)
    state = Repository(args.repo).load()
    staging.stage_key_change(target, state, load_profile(args.profile), _now())
    _print_review(args)


def _renew(args: argparse.Namespace) -> None:
    target = _empty_staging(args)
    staging.stage_renewal(target, Repository(args.repo).load(), args.role, _now())
    _print_review(args)


def _review(args: argparse.Namespace) -> None:
    _print_review(args)


def _sign(args: argparse.Namespace) -> None:
    signer = load_signer(args.key)
    staged = _load_staged(args)
    print(describe_staged(staged))
    _compare_builds(staged, dict(map(_pair, args.built)))
    if not args.yes and not _confirmed("Sign this? [y/N] "):
        raise ReleaseError("not signed")
    roles = staging.sign(Staging(args.staging), staged, signer)
    print(f"Signed: {', '.join(roles)}")


def _merge(args: argparse.Namespace) -> None:
    staged = _load_staged(args)
    other = Staging(args.other).load(Repository(args.repo), _now())
    added = staging.merge(Staging(args.staging), staged, other)
    print(f"Signatures added: {added}")


def _publish(args: argparse.Namespace) -> None:
    signer = load_signer(args.online_key)
    paths = publish.publish(Repository(args.repo), Staging(args.staging), signer, _now())
    print(f"Published. Files verified by a client: {len(paths)}")


def _refresh(args: argparse.Namespace) -> None:
    timestamp = publish.refresh(Repository(args.repo), load_signer(args.online_key), _now())
    print(f"Timestamp version {timestamp.version} expires {timestamp.expires}")


def _verify(args: argparse.Namespace) -> None:
    try:
        trusted_root = args.trusted_root.read_bytes()
    except OSError as error:
        raise ReleaseError(f"cannot read {args.trusted_root}: {error.strerror}") from error
    for path in verify_repository(Repository(args.repo), trusted_root):
        print(f"verified {path}")


def _status(args: argparse.Namespace) -> None:
    print(describe_state(Repository(args.repo).load()))
    if Staging(args.staging).exists():
        print("\nStaged:")
        _print_review(args)


def _approve(args: argparse.Namespace) -> None:
    content = approve.read_content(args.servers)
    text, known = approve.next_list(content, args.pictures, args.network, args.out, _now())
    print(approve.describe(content, known))
    if not args.yes and not _confirmed("Sign this list? [y/N] "):
        raise ReleaseError("not signed")
    signed = approve.sign(text, load_signer(args.key))
    try:
        args.out.write_bytes(signed)
    except OSError as error:
        raise ReleaseError(f"cannot write {args.out}: {error}") from error
    print(f"Written to {args.out}")


def _compare_builds(staged: Staged, built: dict[str, str]) -> None:
    targets = {target.path: target for target in staged.new_targets()}
    unknown = built.keys() - targets.keys()
    if unknown:
        raise ReleaseError(f"no such staged file: {', '.join(sorted(unknown))}")
    for path, target in sorted(targets.items()):
        if path in staged.releases:
            continue  # Its content is part of the review.
        if path not in built:
            print(f"warning: {path} was not compared with a build of your own")
            continue
        _, digest = staging.measure(Path(built[path]), path)
        if digest != target.hashes["sha256"]:
            raise ReleaseError(f"{path} differs from your build, which has sha256 {digest}")
        print(f"{path} matches your build")


def _load_staged(args: argparse.Namespace) -> Staged:
    return Staging(args.staging).load(Repository(args.repo), _now())


def _print_review(args: argparse.Namespace) -> None:
    print(describe_staged(_load_staged(args)))


def _empty_staging(args: argparse.Namespace) -> Staging:
    target = Staging(args.staging)
    if target.exists():
        raise ReleaseError(f"{args.staging} already exists, publish or remove it first")
    return target


def _confirmed(question: str) -> bool:
    """Ask until the answer is clear, because pasted text may land here by accident."""
    while True:
        try:
            answer = input(question).strip().lower()
        except EOFError:
            return False
        if answer in ("y", "yes"):
            return True
        if answer in ("", "n", "no"):
            return False
        print("Please answer y or n.")


def _pair(text: str) -> tuple[str, str]:
    name, separator, value = text.partition("=")
    if not separator or not name or not value:
        raise ReleaseError(f"expected NAME=FILE, got {text!r}")
    return name, value


def _now() -> datetime:
    return datetime.now(UTC)


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="crust-release", description="Prepare, sign and publish Crustline releases."
    )
    commands = parser.add_subparsers(required=True, metavar="COMMAND")

    repo = argparse.ArgumentParser(add_help=False)
    repo.add_argument("--repo", type=Path, default="repo", help="published repository")
    both = argparse.ArgumentParser(add_help=False, parents=[repo])
    both.add_argument("--staging", type=Path, default="staging", help="work in progress")

    token_help = (
        "hsm:KEY_NUMBER?label=TOKEN_LABEL, such as hsm:2 for the only token, "
        "or tpm:NAME for a key in the TPM of this computer"
    )
    key_help = f"private key file, or {token_help}"

    def command(name, function, help, parents=()):
        sub = commands.add_parser(name, help=help, description=help, parents=parents)
        sub.set_defaults(command=function)
        return sub

    sub = command("test-key", _test_key, "Generate a key pair for tests.")
    sub.add_argument("name", help="name of the key owner")
    sub.add_argument("--out", type=Path, default="keys", help="directory for the key files")
    sub.add_argument("--algorithm", choices=ALGORITHMS, default="p256")

    sub = command("tpm-key", _tpm_key, "Create a key in the TPM of this Windows computer.")
    sub.add_argument("name", help="name of the key")
    sub.add_argument("--out", type=Path, default="keys", help="directory for the public key")
    sub.add_argument(
        "--no-pin", action="store_true",
        help="sign without asking, for an online key that a scheduled task uses",
    )  # fmt: skip

    sub = command("delete-tpm-key", _delete_tpm_key, "Delete a key from the TPM, after a trial.")
    sub.add_argument("name", help="name of the key")

    sub = command("file-key", _file_key, "Create a key in an encrypted file.")
    sub.add_argument("name", help="name of the key")
    sub.add_argument("--out", type=Path, default="keys", help="directory for the public key")
    sub.add_argument(
        "--private", type=Path, required=True, metavar="DIR",
        help="directory for the encrypted private key, such as a USB drive",
    )  # fmt: skip

    sub = command("import-key", _import_key, "Read a public key from a hardware token or a TPM.")
    sub.add_argument("name", help="name of the key owner")
    sub.add_argument("--out", type=Path, default="keys", help="directory for the key file")
    sub.add_argument("--key", required=True, metavar="ADDRESS", help=token_help)

    sub = command("init", _init, "Stage a new repository from a profile.", [both])
    sub.add_argument("--profile", type=Path, required=True)

    sub = command("add-release", _add_release, "Stage a release in a channel.", [both])
    sub.add_argument("--channel", required=True)
    sub.add_argument("--version", required=True)
    sub.add_argument("--component", default="crustd")
    sub.add_argument(
        "--artifact", action="append", required=True, metavar="PLATFORM=FILE",
        help="e.g. linux-x86_64=target/release/crustd, repeatable",
    )  # fmt: skip
    sub.add_argument("--type", choices=RELEASE_TYPES, default=REGULAR)
    sub.add_argument("--min-supported-version")
    sub.add_argument("--enforce-after", metavar="DATE", help="e.g. 2027-06-01T00:00:00Z")
    sub.add_argument(
        "--min-secure-version", metavar="VERSION",
        help="nodes stop accepting older versions",
    )  # fmt: skip
    sub.add_argument(
        "--drop", action="append", default=[], metavar="VERSION",
        help="stop offering an old version, repeatable",
    )  # fmt: skip

    sub = command(
        "change-keys", _change_keys, "Stage the keys and thresholds of a changed profile.", [both]
    )
    sub.add_argument("--profile", type=Path, required=True)

    sub = command("renew", _renew, "Stage new versions with a later expiry date.", [both])
    sub.add_argument(
        "--role", action="append", required=True, metavar="ROLE",
        help="root, targets or a channel, repeatable",
    )  # fmt: skip

    command("review", _review, "Show what is staged and who has signed it.", [both])

    sub = command("sign", _sign, "Review the staged changes and sign them.", [both])
    sub.add_argument("--key", required=True, help=key_help)
    sub.add_argument(
        "--built", action="append", default=[], metavar="TARGET=FILE",
        help="compare a staged file with your own build, repeatable",
    )  # fmt: skip
    sub.add_argument("--yes", action="store_true", help="do not ask for confirmation")

    sub = command("merge", _merge, "Take over signatures from a copy of the staging.", [both])
    sub.add_argument("--from", dest="other", type=Path, required=True)

    sub = command("publish", _publish, "Publish the staged changes.", [both])
    sub.add_argument("--online-key", required=True, help=key_help)

    sub = command("refresh", _refresh, "Renew the timestamp. Meant to run daily.", [repo])
    sub.add_argument("--online-key", required=True, help=key_help)

    sub = command("verify", _verify, "Check a repository as a client would.", [repo])
    sub.add_argument("--trusted-root", type=Path, required=True)

    command("status", _status, "Show the published state and what is staged.", [both])

    sub = command("approve", _approve, "Sign the list of servers that a launcher shows.")
    sub.add_argument(
        "servers",
        type=Path,
        help="text file with a ServerID and a name in each line, or a JSON file, which can also "
        "have cards and refused servers",
    )
    sub.add_argument("--network", required=True, help="16 hexadecimal digits")
    sub.add_argument(
        "--pictures", action="append", default=[], metavar="URL",
        help="folder with the pictures of the cards, such as that of a CDN. Can be repeated",
    )  # fmt: skip
    sub.add_argument(
        "--out", type=Path, default="approved.json",
        help="the signed list. One that is there already is replaced by a newer version",
    )  # fmt: skip
    sub.add_argument("--key", required=True, help=key_help)
    sub.add_argument("--yes", action="store_true", help="do not ask for confirmation")
    return parser


if __name__ == "__main__":
    sys.exit(main())
