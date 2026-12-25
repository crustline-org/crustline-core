"""Key files used by the proof of concept.

Private keys are plain PEM files, which is acceptable for test keys only. Real
release keys are meant to live on hardware tokens and never to pass through here.
"""

import json
import os
import re
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
from cryptography.hazmat.primitives.serialization import load_pem_private_key, load_pem_public_key
from securesystemslib.signer import CryptoSigner, Key, SSlibKey

from crust_release.errors import ReleaseError

ALGORITHMS = {
    "p256": CryptoSigner.generate_ecdsa,
    "ed25519": CryptoSigner.generate_ed25519,
}
SCHEMES = {"ecdsa-sha2-nistp256", "ed25519"}

# Shown to signers next to a key. TUF clients ignore fields they do not know.
OWNER_FIELD = "x-crustline-owner"

_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}")


def check_owner_name(name: str) -> None:
    if not _NAME.fullmatch(name):
        raise ReleaseError(f"invalid key name {name!r}: use letters, digits, '-' and '_'")


def create_test_key(name: str, directory: Path, algorithm: str) -> Path:
    """Write `<name>.pem` and `<name>.pub.json`, and return the private key path."""
    check_owner_name(name)
    signer = ALGORITHMS[algorithm]()
    directory.mkdir(parents=True, exist_ok=True)
    private_path = directory / f"{name}.pem"
    public_path = directory / f"{name}.pub.json"
    if public_path.exists():
        raise ReleaseError(f"{public_path} already exists")
    try:
        descriptor = os.open(private_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError:
        raise ReleaseError(f"{private_path} already exists") from None
    with os.fdopen(descriptor, "wb") as file:
        file.write(signer.private_bytes)
    public = {"keyid": signer.public_key.keyid, "key": signer.public_key.to_dict()}
    public_path.write_text(json.dumps(public, indent=2) + "\n")
    return private_path


def load_signer(path: Path) -> CryptoSigner:
    try:
        private_key = load_pem_private_key(path.read_bytes(), password=None)
        signer = CryptoSigner(private_key)
    except (OSError, TypeError, ValueError) as error:
        raise ReleaseError(f"cannot read private key {path}: {error}") from error
    check_key(signer.public_key, str(path))
    return signer


def load_public_key(path: Path, owner: str) -> Key:
    try:
        document = json.loads(path.read_bytes())
        key = Key.from_dict(document["keyid"], document["key"])
    except (OSError, KeyError, TypeError, ValueError, AttributeError) as error:
        raise ReleaseError(f"cannot read public key {path}: {error}") from error
    check_key(key, str(path))
    key.unrecognized_fields[OWNER_FIELD] = owner
    return key


def check_key(key: Key, where: str) -> None:
    """Refuse unexpected algorithms and identifiers that do not belong to the key.

    Clients count identifiers, so one key under two of them would sign twice.
    """
    if key.scheme not in SCHEMES:
        raise ReleaseError(f"{where}: {key.scheme!r} keys are not used for Crustline updates")
    try:
        public = key.keyval["public"]
        if key.scheme == "ed25519":
            crypto_key = Ed25519PublicKey.from_public_bytes(bytes.fromhex(public))
        else:
            crypto_key = load_pem_public_key(public.encode())
        expected = SSlibKey.from_crypto(crypto_key)
    except (KeyError, TypeError, ValueError, AttributeError) as error:
        raise ReleaseError(f"{where}: malformed public key") from error
    if (key.keyid, key.keytype, key.scheme) != (expected.keyid, expected.keytype, expected.scheme):
        raise ReleaseError(f"{where}: the key identifier does not belong to the key")


def owner_of(key: Key) -> str:
    """The declared owner, or the key identifier if the name is not a proper one."""
    name = key.unrecognized_fields.get(OWNER_FIELD)
    return name if isinstance(name, str) and _NAME.fullmatch(name) else key.keyid[:16]
