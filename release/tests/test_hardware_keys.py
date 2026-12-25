"""Signing with keys that never leave a hardware token.

SoftHSM, a token made of software, stands in for the real one. It is used through
the same PKCS#11 interface.
"""

import os
import subprocess
from pathlib import Path

import pytest

MODULES = [
    "/usr/lib/softhsm/libsofthsm2.so",
    "/usr/lib/x86_64-linux-gnu/softhsm/libsofthsm2.so",
]
PIN = "123456"


def run(*command):
    subprocess.run(list(map(str, command)), check=True, capture_output=True, timeout=60)


@pytest.fixture(scope="session")
def tokens(tmp_path_factory):
    """Two tokens, for Alice and Bob, each with a P-256 key in the usual place."""
    module = next((module for module in MODULES if Path(module).exists()), None)
    if not module:
        if os.environ.get("CI"):
            pytest.fail("SoftHSM is not installed")
        pytest.skip("SoftHSM is not installed")
    pytest.importorskip("pkcs11")
    # The PKCS#11 library reads its configuration once per process.
    directory = tmp_path_factory.mktemp("tokens")
    configuration = directory / "softhsm2.conf"
    configuration.write_text(f"directories.tokendir = {directory}\nobjectstore.backend = file\n")
    os.environ["SOFTHSM2_CONF"] = str(configuration)
    os.environ["PYKCS11LIB"] = module
    for name in ("alice", "bob"):
        run(
            "softhsm2-util",
            "--init-token",
            "--free",
            "--label",
            name,
            "--pin",
            PIN,
            "--so-pin",
            PIN,
        )
        run(
            "pkcs11-tool", "--module", module, "--token-label", name, "--login", "--pin", PIN,
            "--keypairgen", "--key-type", "EC:prime256v1", "--id", "02", "--usage-sign",
        )  # fmt: skip
    yield
    del os.environ["SOFTHSM2_CONF"], os.environ["PYKCS11LIB"]


@pytest.fixture
def pins(monkeypatch):
    """The PINs that a person enters when asked."""
    answers = []
    monkeypatch.setattr("crust_release.keys.getpass", lambda prompt: answers.pop(0))
    return answers


@pytest.fixture
def hardware_team(team, tokens, pins):
    for name in ("alice", "bob"):
        team.key(name).unlink()
        (team.base / "keys" / f"{name}.pub.json").unlink()
        team.ok("import-key", name, "--out", team.base / "keys", "--key", f"hsm:2?label={name}")
    return team


def sign(team, name):
    return ["sign", *team.dirs(), "--key", f"hsm:2?label={name}", "--yes"]


def test_release_is_signed_with_two_tokens(hardware_team, pins):
    team = hardware_team
    team.init()
    for name in ("alice", "bob"):
        # The PIN is asked once, although several roles are signed.
        pins.append(PIN)
        assert "Signed: root, targets, stable, stable-priority" in team.ok(*sign(team, name))
        assert not pins
    team.sign("carol")
    team.publish()

    team.add("stable", "1.0.0")
    for name in ("alice", "bob"):
        pins.append(PIN)
        team.ok(*sign(team, name))
    team.publish()
    assert "stable/crustd-1.0.0.json" in team.ok("status", *team.dirs())


def test_import_writes_no_private_key(hardware_team):
    keys = hardware_team.base / "keys"
    assert (keys / "alice.pub.json").exists()
    assert not (keys / "alice.pem").exists()


def test_wrong_pin_signs_nothing(hardware_team, pins):
    team = hardware_team
    team.init()
    pins.append("000000")
    assert "PinIncorrect" in team.fails(*sign(team, "alice"))
    assert "nobody yet" in team.ok("review", *team.dirs())


@pytest.mark.parametrize(
    ("key", "reason"),
    [
        ("hsm:2?label=nobody", "No PKCS#11 token"),
        ("hsm:7?label=alice", "could not find"),
        ("hsm:x", "hsm:x"),
    ],
)
def test_missing_key_is_reported(team, tokens, pins, key, reason):
    pins.append(PIN)
    assert reason in team.fails("import-key", "eve", "--out", team.base / "keys", "--key", key)


def test_import_never_replaces_a_key(hardware_team):
    keys = hardware_team.base / "keys"
    error = hardware_team.fails("import-key", "alice", "--out", keys, "--key", "hsm:2?label=bob")
    assert "already exists" in error


def test_module_must_be_named(team, tokens, monkeypatch):
    monkeypatch.delenv("PYKCS11LIB")
    assert "PYKCS11LIB" in team.fails("import-key", "eve", "--out", team.base, "--key", "hsm:2")
