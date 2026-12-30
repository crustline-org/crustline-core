"""The signed list of servers that a launcher and its module show.

The owner writes one server in each line, the first one on top: its ServerID, then a
name for the people who read the file. Empty lines and those with `#` do not count.

Or it is a JSON file, as the desk writes it. Then each server can have cards with the pictures
that players may see of it in each game, and with texts in place of its own. An open list also
lets new servers in, without pictures and below the others, unless they are refused.
"""

import json
import re
from collections.abc import Callable
from datetime import datetime
from pathlib import Path
from typing import Any

from securesystemslib.signer import Signer

from crust_release.errors import ReleaseError

# Comes before the text that is signed, so that the signature is good for nothing
# else, and none for something else is good here. Launchers check the same text.
PURPOSE = b"opentrack approved servers v1\n"

_ID = re.compile(r"[0-9a-f]{64}")
_NETWORK = re.compile(r"[0-9a-f]{16}")
# Launchers do not read more.
_MAX_FILE = 1024 * 1024

Server = dict[str, Any]
# What is signed, but for the network, the version and the folders with the pictures.
Content = dict[str, Any]
Check = Callable[[Any], bool]


def _text(value: Any) -> bool:
    # Servers write shorter ones, so this only keeps the list small.
    return isinstance(value, str) and len(value) <= 256


def _hash(value: Any) -> bool:
    return isinstance(value, str) and _ID.fullmatch(value) is not None


def _maybe(check: Check) -> Check:
    return lambda value: value is None or check(value)


def _list(check: Check) -> Check:
    return lambda value: isinstance(value, list) and all(map(check, value))


def _fields(required: dict[str, Check], optional: dict[str, Check]) -> Check:
    checks = required | optional

    def check(value: Any) -> bool:
        return (
            isinstance(value, dict)
            and required.keys() <= value.keys() <= checks.keys()
            and all(checks[name](field) for name, field in value.items())
        )

    return check


_TEXTS = {"name": _maybe(_text), "mode": _maybe(_text), "summary": _maybe(_text)}
_PICTURE = {"picture": _maybe(_hash)}
_CARD = _fields(
    {"game": _text},
    _TEXTS
    | _PICTURE
    | {
        "screen": _maybe(_fields({}, _PICTURE)),
        "project": _maybe(_fields({"id": _hash}, _TEXTS | _PICTURE)),
        # Which pictures are not those of the server, for the page of its owner.
        "edited": _list(_text),
    },
)
_CONTENT = _fields(
    {"servers": lambda value: isinstance(value, list)},
    {
        "open": lambda value: isinstance(value, bool),
        "refused": _list(_hash),
        # Pictures that will not be shown, for the page of their owner.
        "rejected": _list(_hash),
    },
)


def read_content(path: Path) -> Content:
    return _read_json(path) if path.suffix == ".json" else {"servers": _read_lines(path)}


def _read_json(path: Path) -> Content:
    """A launcher skips a card that it cannot read, so mistakes must not get there."""
    try:
        content = json.loads(path.read_bytes())
    except (OSError, ValueError) as error:
        raise ReleaseError(f"cannot read {path}: {error}") from error
    if isinstance(content, list):
        content = {"servers": content}
    if not _CONTENT(content):
        raise ReleaseError(f"{path}: a field is missing, unknown or malformed")
    known = set(content.get("refused", []))
    for number, server in enumerate(content["servers"], 1):
        where = f"{path}, server {number}"
        if not _fields({"id": _hash, "name": _text}, {"cards": _list(_CARD)})(server):
            raise ReleaseError(f"{where}: a field is missing, unknown or malformed")
        if not server["name"].strip() or not server["name"].isprintable():
            raise ReleaseError(f"{where}: the name cannot be shown")
        if server["id"] in known:
            raise ReleaseError(f"{where}: this server is in the list already, or refused")
        known.add(server["id"])
        games = [card["game"] for card in server.get("cards", [])]
        if len(games) != len(set(games)):
            raise ReleaseError(f"{where}: a game has two cards")
    return content


def _read_lines(path: Path) -> list[Server]:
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
    wanted: Content, pictures: list[str], network: str, previous: Path, now: datetime
) -> tuple[str, Content]:
    """The text to sign, and the list before.

    Launchers take only a higher version. It is the time, so that it still rises when
    the list before is lost.
    """
    if not _NETWORK.fullmatch(network):
        raise ReleaseError("a network has 16 hexadecimal digits")
    for folder in pictures:
        if not folder.startswith("https://") or not folder.endswith("/"):
            raise ReleaseError(f"{folder}: a folder with pictures is https://…/")
    version = int(now.timestamp())
    known: Content = {"servers": []}
    if previous.exists():
        try:
            before = json.loads(json.loads(previous.read_bytes())["signed"])
            version = max(version, before["version"] + 1)
            known = {"servers": before["servers"], "refused": before.get("refused", [])}
        except (OSError, KeyError, TypeError, ValueError) as error:
            raise ReleaseError(f"{previous} is not a signed list: {error}") from error
    content: dict[str, Any] = {"network": network, "version": version}
    if pictures:
        content["pictures"] = pictures
    content |= wanted
    return json.dumps(content, ensure_ascii=False, separators=(",", ":")), known


def describe(content: Content, previous: Content) -> str:
    servers, known = content["servers"], previous["servers"]
    before = {server["id"]: server for server in known}

    def news(server: Server) -> str:
        if server["id"] not in before:
            return "  (new)"
        is_same = server.get("cards") == before[server["id"]].get("cards")
        return "" if is_same else "  (other texts or pictures)"

    now = {server["id"] for server in servers}
    lines = [
        f"{place:3}. {server['name']}  {server['id'][:16]}{news(server)}"
        for place, server in enumerate(servers, 1)
    ]
    gone = [f"  -  {s['name']}  {s['id'][:16]}  (removed)" for s in known if s["id"] not in now]
    refused, old = set(content.get("refused", [])), set(previous.get("refused", []))
    lines += gone
    lines += [f"  !  {server[:16]}  (refused now)" for server in sorted(refused - old)]
    lines += [f"  !  {server[:16]}  (no longer refused)" for server in sorted(old - refused)]
    if content.get("open"):
        lines.append("Launchers also show new servers, below these and without pictures.")
    return "\n".join(lines) or "No servers: launchers will show an empty list."


def sign(text: str, signer: Signer) -> bytes:
    if signer.public_key.scheme != "ecdsa-sha2-nistp256":
        raise ReleaseError("launchers accept only P-256 keys for this list")
    signature = signer.sign(PURPOSE + text.encode()).signature
    file = (json.dumps({"signed": text, "signature": signature}, indent=1) + "\n").encode()
    if len(file) > _MAX_FILE:
        raise ReleaseError("the list is too large for launchers")
    return file
