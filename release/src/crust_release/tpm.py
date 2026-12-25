"""Signing keys inside the TPM of a Windows computer.

Windows offers the TPM through its key storage interface (CNG, `ncrypt.dll`). The
key is created in the module and cannot be copied from it. Windows itself asks for
the PIN, in a window of its own, so this program never sees it.
"""

import ctypes
import sys
from ctypes import POINTER, byref, c_ubyte, c_uint32, c_void_p, c_wchar_p, sizeof
from hashlib import sha256
from typing import Any

from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import encode_dss_signature
from securesystemslib.signer import Key, Signature, Signer, SSlibKey

from crust_release.errors import ReleaseError

PROVIDER = "Microsoft Platform Crypto Provider"
KEY_NAME_PREFIX = "crustline-release-"

_ALGORITHM = "ECDSA_P256"
_NUMBER_SIZE = 32
_PUBLIC_BLOB = "ECCPUBLICBLOB"
_PUBLIC_MAGIC = b"ECS1"
_PERSIST = 0x80000000
_ALLOW_SIGNING = 0x2
_FORCE_HIGH_PROTECTION = 0x2

_KEY_EXISTS = 0x8009000F
_KEY_MISSING = 0x80090016


class _UiPolicy(ctypes.Structure):
    _fields_ = (
        ("version", c_uint32),
        ("flags", c_uint32),
        ("creation_title", c_wchar_p),
        ("friendly_name", c_wchar_p),
        ("description", c_wchar_p),
    )


class _CngError(Exception):
    def __init__(self, status: int):
        self.status = status
        text = ctypes.FormatError(ctypes.c_int32(status).value).strip()
        super().__init__(f"{text} (0x{status:08X})")


class TpmSigner(Signer):
    """Signs with one key. Windows asks for its PIN once per run of the program."""

    def __init__(self, library: Any, handle: c_void_p):
        self._library = library
        self._handle = handle
        self._public_key = SSlibKey.from_crypto(_public_key(library, handle))

    @classmethod
    def from_priv_key_uri(cls, priv_key_uri: str, public_key: Key, secrets_handler=None) -> Signer:
        raise NotImplementedError("keys are opened by name, see open_key")

    @property
    def public_key(self) -> Key:
        return self._public_key

    def sign(self, payload: bytes) -> Signature:
        digest = sha256(payload).digest()
        signature = (c_ubyte * (2 * _NUMBER_SIZE))()
        size = c_uint32()
        try:
            _call(
                self._library.NCryptSignHash,
                self._handle, None, digest, len(digest),
                signature, sizeof(signature), byref(size), 0,
            )  # fmt: skip
        except _CngError as error:
            raise ReleaseError(f"the TPM did not sign: {error}") from error
        # Windows returns two bare numbers, while TUF expects them in DER.
        raw = bytes(signature)
        r = int.from_bytes(raw[:_NUMBER_SIZE], "big")
        s = int.from_bytes(raw[_NUMBER_SIZE:], "big")
        return Signature(self._public_key.keyid, encode_dss_signature(r, s).hex())


def create_key(name: str, *, pin: bool) -> TpmSigner:
    """Create a key that stays in the TPM. An existing one is never replaced."""
    library, provider = _open_provider()
    handle = c_void_p()
    try:
        _call(
            library.NCryptCreatePersistedKey,
            provider, byref(handle), _ALGORITHM, KEY_NAME_PREFIX + name, 0, 0,
        )  # fmt: skip
        _set_property(library, handle, "Key Usage", c_uint32(_ALLOW_SIGNING))
        if pin:
            policy = _UiPolicy(
                version=1,
                flags=_FORCE_HIGH_PROTECTION,
                creation_title="Crustline release key",
                friendly_name=f"Crustline release key {name}",
                description="Signs Crustline releases. Choose a PIN that is used nowhere else.",
            )
            _set_property(library, handle, "UI Policy", policy)
        _call(library.NCryptFinalizeKey, handle, 0)
        return TpmSigner(library, handle)
    except _CngError as error:
        if error.status == _KEY_EXISTS:
            raise ReleaseError(f"the TPM already holds a key named {name}") from error
        raise ReleaseError(
            f"cannot create a key in the TPM: {error}. "
            "Run tpm.msc to see whether this computer has a TPM 2.0 that is ready for use"
        ) from error


def open_key(name: str) -> TpmSigner:
    library, provider = _open_provider()
    handle = c_void_p()
    try:
        _call(library.NCryptOpenKey, provider, byref(handle), KEY_NAME_PREFIX + name, 0, 0)
        return TpmSigner(library, handle)
    except _CngError as error:
        if error.status == _KEY_MISSING:
            raise ReleaseError(
                f"the TPM of this computer holds no key named {name} for this user"
            ) from error
        raise ReleaseError(f"cannot use the key {name} in the TPM: {error}") from error


def delete_key(name: str) -> None:
    signer = open_key(name)
    try:
        _call(signer._library.NCryptDeleteKey, signer._handle, 0)
    except _CngError as error:
        raise ReleaseError(f"cannot delete the key {name}: {error}") from error


def _open_provider() -> tuple[Any, c_void_p]:
    if sys.platform != "win32":
        raise ReleaseError("keys in a TPM are supported only on Windows")
    library = ctypes.WinDLL("ncrypt")
    pointer, number, text = c_void_p, c_uint32, c_wchar_p
    for function, arguments in {
        "NCryptOpenStorageProvider": (POINTER(pointer), text, number),
        "NCryptCreatePersistedKey": (pointer, POINTER(pointer), text, text, number, number),
        "NCryptOpenKey": (pointer, POINTER(pointer), text, number, number),
        "NCryptSetProperty": (pointer, text, pointer, number, number),
        "NCryptFinalizeKey": (pointer, number),
        "NCryptDeleteKey": (pointer, number),
        "NCryptExportKey": (
            pointer, pointer, text, pointer, pointer, number, POINTER(number), number,
        ),
        "NCryptSignHash": (
            pointer, pointer, pointer, number, pointer, number, POINTER(number), number,
        ),
    }.items():  # fmt: skip
        getattr(library, function).argtypes = arguments
        getattr(library, function).restype = c_uint32
    provider = c_void_p()
    try:
        _call(library.NCryptOpenStorageProvider, byref(provider), PROVIDER, 0)
    except _CngError as error:
        raise ReleaseError(f"cannot reach the TPM: {error}") from error
    return library, provider


def _public_key(library: Any, handle: c_void_p) -> ec.EllipticCurvePublicKey:
    blob = (c_ubyte * (8 + 2 * _NUMBER_SIZE))()
    size = c_uint32()
    _call(
        library.NCryptExportKey,
        handle, None, _PUBLIC_BLOB, None, blob, sizeof(blob), byref(size), 0,
    )  # fmt: skip
    data = bytes(blob)
    if data[:8] != _PUBLIC_MAGIC + _NUMBER_SIZE.to_bytes(4, "little"):
        raise ReleaseError("the key in the TPM is not a P-256 signing key")
    return ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), b"\x04" + data[8:])


def _set_property(library: Any, handle: c_void_p, name: str, value: Any) -> None:
    _call(library.NCryptSetProperty, handle, name, byref(value), sizeof(value), _PERSIST)


def _call(function: Any, *arguments: Any) -> None:
    status = function(*arguments)
    if status:
        raise _CngError(status)
