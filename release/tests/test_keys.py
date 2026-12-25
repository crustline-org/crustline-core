import json
import stat
import sys

import pytest


def test_generates_p256_key_by_default(team):
    public = json.loads((team.base / "keys/alice.pub.json").read_text())
    assert public["key"]["scheme"] == "ecdsa-sha2-nistp256"


def test_generates_ed25519_key_on_request(team):
    team.ok("test-key", "dave", "--out", team.base / "keys", "--algorithm", "ed25519")
    public = json.loads((team.base / "keys/dave.pub.json").read_text())
    assert public["key"]["scheme"] == "ed25519"


@pytest.mark.skipif(sys.platform == "win32", reason="Windows has no such permission bits")
def test_private_key_is_readable_only_by_its_owner(team):
    assert stat.S_IMODE(team.key("alice").stat().st_mode) == 0o600


def test_public_file_does_not_contain_the_private_key(team):
    assert "PRIVATE" not in (team.base / "keys/alice.pub.json").read_text()


def test_refuses_to_overwrite_a_key(team):
    before = team.key("alice").read_bytes()
    assert "already exists" in team.fails("test-key", "alice", "--out", team.base / "keys")
    assert team.key("alice").read_bytes() == before


def test_refuses_a_name_that_is_a_path(team):
    assert "name" in team.fails("test-key", "../mallory", "--out", team.base / "keys")
