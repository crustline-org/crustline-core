"""Tries an adapter with the newest server that its multiplayer has released.

    cargo build -p crustline-node -p crustline-hub -p crustline-client
    uv run --with cryptography --with blake3 adapters/watch/watch.py NAME target/debug

NAME is `fastermp`, `americasm`, `vi-mp`, `vi-mp-beta` or `revivedmp`. VI:MP has
its simulated players only for Windows, so it is tried there, and the others on
Linux. `result.json` then says how it went.

This runs programs that others have written. It reads only their releases, never
their source, and starts nothing that the authors have not signed, as far as they
sign. So give it no secrets.
"""

import hashlib
import json
import os
import re
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
import zipfile
from pathlib import Path
from urllib.error import HTTPError, URLError

import blake3
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

ADAPTERS = Path(__file__).resolve().parents[1]
# The same as in `brand/brand.json` of opentrack-launcher.
FASTERMP = "https://fastermp.app/downloads/"
FASTERMP_KEY = "4ff860b1fac61cad8bddc5d74929ec740df2a81506e20d71ad8309efe26e0377"
AMERICASM = "https://git.gtahub.st/api/v1/repos/Vonsek/AmericasM/releases?limit=30"
AMERICASM_KEY = "dbcc7b2b3a2d5cda645c04c7f73132f406e714e7910f0a7185c89ea4bbc7ffea"
AMERICASM_PURPOSE = b"AMERICASM-ASI-RELEASE-V1\0"
VI_MP = "https://api.github.com/repos/VI-MP/VI-MP/releases?per_page=30"
VI_MP_KEY = "1a580cfa5da30432e79d58a92c3f0f53ec328f2563d3cac3a9ad005685750943"
REVIVEDMP = "https://git.revive.mp/api/v1/repos/ReVIved/ReVIved-MP/releases?limit=30"

VERSION = re.compile(r"v\d+(\.\d+)+(-[0-9A-Za-z.]+)?")
MAX_FILE = 512 * 1024 * 1024
ATTEMPTS = 3
PATIENCE = 15 * 60


class Unavailable(Exception):
    """The site does not have what we expect there."""


def get(url):
    request = urllib.request.Request(url, headers={"User-Agent": "crustline-watch"})
    for attempt in range(1, ATTEMPTS + 1):
        try:
            with urllib.request.urlopen(request, timeout=60) as answer:
                content = answer.read(MAX_FILE + 1)
            if len(content) > MAX_FILE:
                raise Unavailable(f"{url} is too large")
            return content
        except (URLError, TimeoutError, ConnectionError) as error:
            is_final = isinstance(error, HTTPError) and error.code < 500
            if is_final or attempt == ATTEMPTS:
                raise Unavailable(f"{url}: {error}") from error
            time.sleep(10 * attempt)


def verify(key, signature, text):
    try:
        Ed25519PublicKey.from_public_bytes(bytes.fromhex(key)).verify(signature, text)
    except InvalidSignature:
        raise Unavailable("the authors have not signed this") from None


def check_hash(content, sha256, name):
    if hashlib.sha256(content).hexdigest() != sha256:
        raise Unavailable(f"{name} is not the file that the authors have signed")


def newest(url, is_beta=None):
    """The newest release, or only among the betas or the finished ones."""
    fitting = [
        release
        for release in json.loads(get(url))
        if VERSION.fullmatch(release["tag_name"])
        and not release["draft"]
        and is_beta in (None, release["prerelease"])
    ]
    if not fitting:
        raise Unavailable("there is no release")
    return max(fitting, key=lambda release: release["published_at"])


def asset(release, pattern):
    for one in release["assets"]:
        if re.fullmatch(pattern, one["name"]):
            return one["name"], get(one["browser_download_url"])
    raise Unavailable(f"{release['tag_name']} has no file like {pattern}")


def hash_in(sums, name):
    for line in sums.decode().splitlines():
        sha256, _, file = line.partition("  ")
        if file.strip() == name:
            return sha256
    raise Unavailable(f"the signed list does not name {name}")


def unpack(name, content, place):
    """Returns the folder that has everything in it."""
    archive = place / "archive"
    archive.write_bytes(content)
    folder = place / "release"
    if name.endswith(".zip"):
        with zipfile.ZipFile(archive) as file:
            file.extractall(folder)
    else:
        with tarfile.open(archive) as file:
            file.extractall(folder, filter="data")
    archive.unlink()
    inside = list(folder.iterdir())
    return inside[0] if len(inside) == 1 and inside[0].is_dir() else folder


def fastermp(place):
    text = get(FASTERMP + "update.json")
    verify(FASTERMP_KEY, bytes.fromhex(get(FASTERMP + "update.sig").decode().strip()), text)
    manifest = json.loads(text)
    yield f"build {int(manifest['build'])}"
    name = "sixm-server-linux-x86_64"
    content = get(FASTERMP + name)
    check_hash(content, manifest["servers"][name], name)
    server = place / "sixm-server"
    server.write_bytes(content)
    server.chmod(server.stat().st_mode | stat.S_IXUSR)
    yield "fastermp", server


def americasm(place):
    release = newest(AMERICASM, is_beta=False)
    yield release["tag_name"]
    list_name = "SHA256SUMS-servers.txt"
    _, sums = asset(release, re.escape(list_name))
    _, proof = asset(release, re.escape(list_name + ".sig.json"))
    proof = json.loads(proof)
    if proof["filename"] != list_name or "v" + proof["version"] != release["tag_name"]:
        raise Unavailable("the signature is for something else")
    signed = AMERICASM_PURPOSE
    for part in (proof["version"], proof["filename"]):
        signed += struct.pack("<I", len(part.encode())) + part.encode()
    signed += blake3.blake3(sums).digest()
    verify(AMERICASM_KEY, bytes.fromhex(proof["signature_hex"]), signed)
    name, content = asset(release, r"americasm-linux-x86_64\.tar\.gz")
    check_hash(content, hash_in(sums, name), name)
    yield "americasm", unpack(name, content, place)


def vi_mp(place, is_beta=False):
    release = newest(VI_MP, is_beta)
    yield release["tag_name"]
    _, sums = asset(release, r"SHA256SUMS\.txt")
    _, signature = asset(release, r"SHA256SUMS\.txt\.sig")
    verify(VI_MP_KEY, bytes.fromhex(signature.decode().strip()), sums)
    name, content = asset(release, rf"VI-MP-{re.escape(release['tag_name'])}-windows-x64\.zip")
    check_hash(content, hash_in(sums, name), name)
    folder = unpack(name, content, place)
    yield "vi-mp", folder, folder / "vimp-bot.exe"


def vi_mp_beta(place):
    return vi_mp(place, is_beta=True)


def revivedmp(place):
    # Its authors sign nothing.
    release = newest(REVIVEDMP)
    yield release["tag_name"]
    name, content = asset(release, r"ReVIved-[\d.]+-server-linux-x86_64\.tar\.gz")
    yield "revivedmp", unpack(name, content, place)


NAMES = {
    "fastermp": fastermp,
    "americasm": americasm,
    "vi-mp": vi_mp,
    "vi-mp-beta": vi_mp_beta,
    "revivedmp": revivedmp,
}


def attempt(name, programs, place):
    """How it went: `passed`, `failed` or `unavailable`, and why."""
    result = {"name": name, "version": None, "state": "unavailable", "reason": None}
    try:
        steps = NAMES[name](place)
        result["version"] = next(steps)
        print(f"{name}: {result['version']}", flush=True)
        adapter, *arguments = next(steps)
    except (Unavailable, KeyError, TypeError, ValueError, OSError) as error:
        result["reason"] = f"{type(error).__name__}: {error}"
        return result
    # The programs of others get to see nothing of what this one was given.
    kept = ("PATH", "HOME", "TEMP", "TMP", "TMPDIR", "SYSTEMROOT", "USERPROFILE", "LOCALAPPDATA", "APPDATA")
    environment = {key: value for key, value in os.environ.items() if key.upper() in kept}
    environment["PYTHONUTF8"] = "1"
    check = ADAPTERS / adapter / "tests" / "check.py"
    command = [sys.executable, check, programs, *arguments]
    try:
        done = subprocess.run(command, env=environment, stderr=subprocess.PIPE, timeout=PATIENCE)
    except subprocess.TimeoutExpired:
        return result | {"state": "failed", "reason": "the check does not end"}
    errors = done.stderr.decode(errors="replace").strip()
    print(errors, file=sys.stderr)
    if done.returncode == 0:
        return result | {"state": "passed"}
    last = errors.splitlines()[-1] if errors else f"the check ended with {done.returncode}"
    return result | {"state": "failed", "reason": last}


def main():
    if sys.argv[1:3] == ["fastermp", "--only-download"] and len(sys.argv) == 4:
        # For other checks that need the real server.
        place = Path(sys.argv[3])
        place.mkdir()
        print(*fastermp(place))
        return
    if len(sys.argv) != 3 or sys.argv[1] not in NAMES:
        sys.exit(__doc__)
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as place:
        result = attempt(sys.argv[1], Path(sys.argv[2]).resolve(), Path(place))
    Path("result.json").write_text(json.dumps(result))
    print(json.dumps(result))
    sys.exit(result["state"] != "passed")


if __name__ == "__main__":
    main()
