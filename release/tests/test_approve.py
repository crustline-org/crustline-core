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


CARD = {
    "game": "org.example.game",
    "name": "Зелёный остров",
    "summary": "",
    "picture": "c" * 64,
    "screen": {"picture": None},
    "project": {"id": B, "name": "Islands", "picture": "d" * 64},
    "edited": ["picture"],
}


@pytest.fixture
def approve_cards(team, approve):
    def arguments(servers: object, *extra: object) -> list[object]:
        path = team.base / "servers.json"
        path.write_text(json.dumps(servers), encoding="utf-8")
        return [path if str(a).endswith("servers.txt") else a for a in approve("", "alice", *extra)]

    return arguments


def test_signs_what_players_see(team, approve_cards):
    servers = [{"id": A, "name": "One", "cards": [CARD]}, {"id": B, "name": "Two"}]
    folder = "https://cdn.example.org/pictures/"
    team.ok(*approve_cards(servers, "--pictures", folder))
    assert signed(team)["servers"] == servers
    assert signed(team)["pictures"] == [folder]
    servers[0]["cards"] = [CARD | {"summary": "Another"}]
    assert "other texts" in team.ok(*approve_cards(servers))
    assert "https" in team.fails(*approve_cards(servers, "--pictures", "http://example.org/"))


@pytest.mark.parametrize(
    "card",
    [
        {"name": "without a game"},
        CARD | {"picture": "abc"},
        CARD | {"summary": "x" * 257},
        CARD | {"unknown": 1},
        CARD | {"screen": {"texts": ["not for us"]}},
        CARD | {"project": {"name": "without an ID"}},
    ],
)
def test_refuses_a_card_that_launchers_cannot_read(team, approve_cards, card):
    fails = team.fails(*approve_cards([{"id": A, "name": "One", "cards": [card]}]))
    assert "server 1" in fails


def test_refuses_two_cards_for_a_game_and_a_server_that_is_there_twice(team, approve_cards):
    server = {"id": A, "name": "One", "cards": [CARD, CARD]}
    assert "two cards" in team.fails(*approve_cards([server]))
    server = {"id": A, "name": "One"}
    assert "already" in team.fails(*approve_cards([server, server]))


def test_an_open_list_says_who_is_refused(team, approve_cards):
    servers = [{"id": A, "name": "One", "cards": [CARD]}]
    content = {"open": True, "refused": [B], "rejected": ["e" * 64], "servers": servers}
    out = team.ok(*approve_cards(content))
    assert "(refused now)" in out and "new servers" in out
    assert content.items() <= signed(team).items()
    assert "no longer refused" in team.ok(*approve_cards(content | {"refused": []}))
    assert "refused" in team.fails(*approve_cards(content | {"refused": [A]}))
    assert "malformed" in team.fails(*approve_cards(content | {"open": "yes"}))
