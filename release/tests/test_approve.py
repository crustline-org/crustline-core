import json
from pathlib import Path

import pytest
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.hashes import SHA256
from cryptography.hazmat.primitives.serialization import load_pem_private_key

from crust_release.approve import PURPOSE

NETWORK = "0011223344556677"
A, B = "a" * 64, "b" * 64


@pytest.fixture
def approve(team):
    def arguments(text: str, key: str = "alice", *extra: object) -> list[object]:
        servers: Path = team.base / "servers.txt"
        servers.write_text(text, encoding="utf-8")
        out = ["--out", team.base / "approved.json"]
        return [
            "approve", servers, "--network", NETWORK, "--key", team.key(key), *out, "--yes", *extra,
        ]  # fmt: skip

    return arguments


def signed(team) -> dict:
    return json.loads(json.loads((team.base / "approved.json").read_bytes())["signed"])


def test_signs_the_servers_in_their_order(team, approve):
    out = team.ok(*approve(f"# ours\n{B} Зелёный остров\n\n{A.upper()}  Two  \n"))
    assert "(new)" in out
    content = signed(team)
    assert content["network"] == NETWORK
    assert content["servers"] == [{"id": B, "name": "Зелёный остров"}, {"id": A, "name": "Two"}]
    file = json.loads((team.base / "approved.json").read_bytes())
    public = load_pem_private_key(team.key("alice").read_bytes(), None).public_key()
    message = PURPOSE + file["signed"].encode()
    public.verify(bytes.fromhex(file["signature"]), message, ec.ECDSA(SHA256()))


def test_each_list_is_newer_than_the_one_before(team, approve):
    team.ok(*approve(f"{A} One\n{B} Two\n"))
    first = signed(team)["version"]
    out = team.ok(*approve(f"{A} One\n"))
    assert signed(team)["version"] > first
    assert "Two" in out and "(removed)" in out


@pytest.mark.parametrize(
    ("text", "reason"),
    [("abc Name", "64"), (A, "name"), (f"{A} One\n{A} Two", "already"), (f"{A} a\x1b[2J", "name")],
)
def test_refuses_a_mistake_in_the_file(team, approve, text, reason):
    assert reason in team.fails(*approve(text))
    assert not (team.base / "approved.json").exists()


def test_refuses_a_key_that_launchers_do_not_know(team, approve):
    team.ok("test-key", "dave", "--out", team.base / "keys", "--algorithm", "ed25519")
    assert "P-256" in team.fails(*approve(f"{A} One", "dave"))
