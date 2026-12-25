"""Keys of the people who sign.

A private key is held in one of these places:

- on a hardware token that is reached through PKCS#11, such as a YubiKey, with the
  address `hsm:<key number>?label=<token label>`;
- in the TPM of a Windows computer, with the address `tpm:<name>`;
- in a PEM file that is encrypted with a generated passphrase;
- in a plain PEM file, which is acceptable for tests only.
"""

import json
import os
import re
import secrets
from getpass import getpass
from pathlib import Path
from urllib.parse import parse_qsl, urlsplit

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
from cryptography.hazmat.primitives.asymmetric.types import PrivateKeyTypes
from cryptography.hazmat.primitives.serialization import (
    BestAvailableEncryption,
    Encoding,
    PrivateFormat,
    load_pem_private_key,
    load_pem_public_key,
)
from securesystemslib.exceptions import UnsupportedLibraryError
from securesystemslib.signer import CryptoSigner, HSMSigner, Key, Signer, SSlibKey

from crust_release import terminal, tpm
from crust_release.errors import ReleaseError

ALGORITHMS = {
    "p256": CryptoSigner.generate_ecdsa,
    "ed25519": CryptoSigner.generate_ed25519,
}
HARDWARE_PREFIX = "hsm:"
TPM_PREFIX = "tpm:"
SCHEMES = {"ecdsa-sha2-nistp256", "ed25519"}

# Shown to signers next to a key. TUF clients ignore fields they do not know.
OWNER_FIELD = "x-crustline-owner"

# Letters and digits that are not mistaken for each other when written by hand.
_PASSPHRASE_ALPHABET = "23456789ABCDEFGHJKMNPQRSTUVWXYZ"
_PASSPHRASE_GROUPS = 5
_PASSPHRASE_ATTEMPTS = 3
_PASSPHRASE_GROUP_SIZE = 5

_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}")


def check_owner_name(name: str) -> None:
    if not _NAME.fullmatch(name):
        raise ReleaseError(f"invalid key name {name!r}: use letters, digits, '-' and '_'")


def create_test_key(name: str, directory: Path, algorithm: str) -> Path:
    """Write `<name>.pem` and `<name>.pub.json`, and return the private key path."""
    check_owner_name(name)
    signer = ALGORITHMS[algorithm]()
    public_path = _new_public_key_path(name, directory)
    private_path = directory / f"{name}.pem"
    _write_private_key(private_path, signer.private_bytes)
    _write_public_key(public_path, signer.public_key)
    return private_path


def create_file_key(name: str, directory: Path, private_directory: Path) -> Path:
    """Hand over a passphrase, then write the encrypted key and return its path.

    The passphrase is generated, not chosen: whoever finds the file can try as many
    as they like, so it has to be beyond guessing.
    """
    check_owner_name(name)
    public_path = _new_public_key_path(name, directory)
    private_path = private_directory / f"{name}.pem"
    if private_path.exists():
        raise ReleaseError(f"{private_path} already exists")
    signer = CryptoSigner.generate_ecdsa()
    passphrase = "-".join(
        "".join(secrets.choice(_PASSPHRASE_ALPHABET) for _ in range(_PASSPHRASE_GROUP_SIZE))
        for _ in range(_PASSPHRASE_GROUPS)
    )
    normalized = _normalized_passphrase(passphrase)
    terminal.hand_over(passphrase, lambda typed: _normalized_passphrase(typed) == normalized)
    encrypted = load_pem_private_key(signer.private_bytes, password=None).private_bytes(
        Encoding.PEM,
        PrivateFormat.PKCS8,
        BestAvailableEncryption(normalized),
    )
    _write_private_key(private_path, encrypted)
    _write_public_key(public_path, signer.public_key)
    return private_path


def create_tpm_key(name: str, directory: Path, *, pin: bool) -> Path:
    """Create a key in the TPM and write `<name>.pub.json`."""
    check_owner_name(name)
    public_path = _new_public_key_path(name, directory)
    _write_public_key(public_path, tpm.create_key(name, pin=pin).public_key)
    return public_path


def delete_tpm_key(name: str) -> None:
    check_owner_name(name)
    tpm.delete_key(name)


def _write_private_key(private_path: Path, content: bytes) -> None:
    private_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        descriptor = os.open(private_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError:
        raise ReleaseError(f"{private_path} already exists") from None
    with os.fdopen(descriptor, "wb") as file:
        file.write(content)


def _new_public_key_path(name: str, directory: Path) -> Path:
    path = directory / f"{name}.pub.json"
    if path.exists():
        raise ReleaseError(f"{path} already exists")
    return path


def _normalized_passphrase(text: str) -> bytes:
    """Only letters and digits matter when a passphrase is typed, and not their case."""
    return "".join(filter(str.isalnum, text)).upper().encode()


def import_public_key(name: str, directory: Path, address: str) -> Path:
    """Write `<name>.pub.json` for a key on a token or in a TPM. The private key stays there."""
    check_owner_name(name)
    if not address.startswith((HARDWARE_PREFIX, TPM_PREFIX)):
        raise ReleaseError(f"expected an address such as hsm:2 or tpm:NAME, got {address!r}")
    path = _new_public_key_path(name, directory)
    key = load_signer(address).public_key
    _write_public_key(path, key)
    return path


def _write_public_key(path: Path, key: Key) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    public = {"keyid": key.keyid, "key": key.to_dict()}
    path.write_text(json.dumps(public, indent=2) + "\n")


def load_signer(key: str) -> Signer:
    """A signer for a private key file or for the address of a key."""
    if key.startswith(HARDWARE_PREFIX):
        signer = _load_hardware_signer(key)
        check_key(signer.public_key, key)
        return signer
    if key.startswith(TPM_PREFIX):
        name = key.removeprefix(TPM_PREFIX)
        check_owner_name(name)
        return tpm.open_key(name)
    path = Path(key)
    try:
        content = path.read_bytes()
        if b"BEGIN ENCRYPTED PRIVATE KEY" in content:
            signer = CryptoSigner(_decrypt(content, path))
        else:
            signer = CryptoSigner(load_pem_private_key(content, password=None))
    except (OSError, TypeError, ValueError) as error:
        raise ReleaseError(f"cannot read private key {path}: {error}") from error
    check_key(signer.public_key, str(path))
    return signer


def _decrypt(content: bytes, path: Path) -> PrivateKeyTypes:
    for attempts_left in reversed(range(_PASSPHRASE_ATTEMPTS)):
        passphrase = terminal.ask_secret(f"Passphrase for {path} (it stays invisible): ")
        try:
            return load_pem_private_key(content, _normalized_passphrase(passphrase))
        except (TypeError, ValueError):  # An empty passphrase is a TypeError.
            if attempts_left:
                print("The passphrase does not fit this file. Try again.")
    raise ReleaseError(f"cannot read private key {path}: the passphrase does not fit")


def _load_hardware_signer(address: str) -> HSMSigner:
    entered: list[str] = []

    def pin(_: str) -> str:
        # Several roles are signed in a row. A wrong PIN is not tried again,
        # because the first failure ends the program.
        if not entered:
            entered.append(getpass(f"PIN for {address}: "))
        return entered[0]

    try:
        location = urlsplit(address)
        number = int(location.path) if location.path else None
        label = dict(parse_qsl(location.query)).get("label")
        uri, public_key = HSMSigner.import_(number, label, pin)
        return HSMSigner.from_priv_key_uri(uri, public_key, pin)
    except UnsupportedLibraryError as error:
        raise ReleaseError("install crust-release[hsm] to use hardware keys") from error
    except Exception as error:  # The drivers of tokens raise errors of many kinds.
        raise ReleaseError(f"cannot use the key {address}: {describe_error(error)}") from error


def describe_error(error: BaseException) -> str:
    """Token errors often have no text of their own, only a telling class name."""
    return str(error) or type(error).__name__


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
