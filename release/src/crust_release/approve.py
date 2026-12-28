"""The signed list of servers that a launcher and its module show.

The owner writes one server in each line, the first one on top: its ServerID, then a
name for the people who read the file. Empty lines and those with `#` do not count.
"""

import json
import re
from datetime import datetime
from pathlib import Path

from securesystemslib.signer import Signer

from crust_release.errors import ReleaseError

# Comes before the text that is signed, so that the signature is good for nothing
# else, and none for something else is good here. Launchers check the same text.
PURPOSE = b"opentrack approved servers v1\n"

_ID = re.compile(r"[0-9a-f]{64}")
_NETWORK = re.compile(r"[0-9a-f]{16}")


def read_servers(path: Path) -> list[dict[str, str]]:
    try:
        lines = path.read_text(encoding="utf-8-sig").splitlines()
    except (OSError, UnicodeDecodeError) as error:
        raise ReleaseError(f"cannot read {path}: {error}") from error
    servers: dict[str, str] = {}
    for number, line in enumerate(lines, 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        server, _, name = line.strip().partition(" ")
        server, name = server.lower(), name.strip()
        if not _ID.fullmatch(server):
            raise ReleaseError(f"{path}, line {number}: a ServerID has 64 hexadecimal digits")
        if not name or not name.isprintable():
            raise ReleaseError(f"{path}, line {number}: a name has to follow the ServerID")
        if server in servers:
            raise ReleaseError(f"{path}, line {number}: this server is in the list already")
        servers[server] = name
    return [{"id": server, "name": name} for server, name in servers.items()]


def next_list(
    servers: list[dict[str, str]], network: str, previous: Path, now: datetime
) -> tuple[str, list[dict[str, str]]]:
    """The text to sign, and the servers of the list before.

    Launchers take only a higher version. It is the time, so that it still rises when
    the list before is lost.
    """
    if not _NETWORK.fullmatch(network):
        raise ReleaseError("a network has 16 hexadecimal digits")
    version, known = int(now.timestamp()), []
    if previous.exists():
        try:
            before = json.loads(json.loads(previous.read_bytes())["signed"])
            version = max(version, before["version"] + 1)
            known = before["servers"]
        except (OSError, KeyError, TypeError, ValueError) as error:
            raise ReleaseError(f"{previous} is not a signed list: {error}") from error
    content = {"network": network, "version": version, "servers": servers}
    return json.dumps(content, ensure_ascii=False, separators=(",", ":")), known


def describe(servers: list[dict[str, str]], known: list[dict[str, str]]) -> str:
    before = {server["id"] for server in known}
    now = {server["id"] for server in servers}
    lines = [
        f"{place:3}. {server['name']}  {server['id'][:16]}"
        + ("" if server["id"] in before else "  (new)")
        for place, server in enumerate(servers, 1)
    ]
    gone = [f"  -  {s['name']}  {s['id'][:16]}  (removed)" for s in known if s["id"] not in now]
    return "\n".join([*lines, *gone]) or "No servers: launchers will show an empty list."


def sign(text: str, signer: Signer) -> bytes:
    if signer.public_key.scheme != "ecdsa-sha2-nistp256":
        raise ReleaseError("launchers accept only P-256 keys for this list")
    signature = signer.sign(PURPOSE + text.encode()).signature
    return (json.dumps({"signed": text, "signature": signature}, indent=1) + "\n").encode()
