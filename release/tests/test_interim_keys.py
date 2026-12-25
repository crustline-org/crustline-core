"""One person without hardware tokens: a key in the TPM and two encrypted files.

On Windows, the software key store stands in for the TPM. It is used through the
same interface, but shows no PIN window. Elsewhere, an encrypted file stands in.
"""

import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

from crust_release import tpm

PROFILE = Path(__file__).parent.parent / "profiles/solo.toml"
TARGET = "stable/crustd-1.0.0-linux-x86_64"
WINDOWS = sys.platform == "win32"


@pytest.fixture
def store(monkeypatch, tmp_path_factory):
    """A key store of Windows, with names that no other test uses."""
    if not WINDOWS:
        pytest.skip("needs Windows")
    monkeypatch.setattr(tpm, "PROVIDER", "Microsoft Software Key Storage Provider")
    unique = re.sub(r"[^A-Za-z0-9]", "-", str(tmp_path_factory.mktemp("store")))
    monkeypatch.setattr(tpm, "KEY_NAME_PREFIX", f"crustline-test{unique}-")


class Solo:
    def __init__(self, team, monkeypatch):
        self.team = team
        self.keys = team.base / "solo-keys"
        self.passphrases = {}
        self.addresses = {}
        self.shown = None
        monkeypatch.setattr("crust_release.terminal.getpass", self._answer)
        monkeypatch.setattr("crust_release.terminal.hand_over", self._take)

    def _answer(self, prompt):
        return next(text for path, text in self.passphrases.items() if path in prompt)

    def _take(self, passphrase, is_same):
        assert is_same(passphrase)
        self.shown = passphrase

    def file_key(self, name):
        path = self.team.base / f"drive-{name}" / f"{name}.pem"
        out = self.team.ok("file-key", name, "--out", self.keys, "--private", path.parent)
        assert self.shown not in out
        self.passphrases[str(path)] = self.shown
        self.addresses[name] = path

    def tpm_key(self, name, *options):
        self.team.ok("tpm-key", name, "--out", self.keys, *options)
        self.addresses[name] = f"tpm:{name}"

    def sign(self, *names):
        for name in names:
            self.team.ok("sign", *self.team.dirs(), "--key", self.addresses[name], "--yes")

    def publish(self):
        self.team.ok("publish", *self.team.dirs(), "--online-key", self.addresses["online"])

    def start(self):
        profile = self.team.base / "profile.toml"
        profile.write_text(PROFILE.read_text().replace("keys/", f"{self.keys.name}/"))
        self.team.init()
        self.sign("laptop", "usb-1")
        self.publish()
        shutil.copy(self.team.repo / "metadata/1.root.json", self.team.base / "first-root.json")
        self.release("1.0.0", "laptop", "usb-1")

    def release(self, version, *signers):
        self.team.add("stable", version)
        self.sign(*signers)
        self.publish()

    def replace(self, old, new, *signers):
        text = (self.team.base / "profile.toml").read_text()
        (self.team.base / "profile.toml").write_text(re.sub(rf"\b{old}\b", new, text))
        self.team.ok("change-keys", *self.team.dirs(), "--profile", self.team.base / "profile.toml")
        self.sign(*signers)
        self.publish()

    def verify(self):
        """What a node sees that knows only the first root."""
        root = self.team.base / "first-root.json"
        return self.team.ok("verify", "--repo", self.team.repo, "--trusted-root", root)


@pytest.fixture
def solo(team, monkeypatch):
    return Solo(team, monkeypatch)


@pytest.fixture
def started(solo, request):
    if WINDOWS:
        request.getfixturevalue("store")
        solo.tpm_key("laptop", "--no-pin")
        solo.tpm_key("online", "--no-pin")
    else:
        solo.file_key("laptop")
        solo.file_key("online")
    solo.file_key("usb-1")
    solo.file_key("usb-2")
    solo.start()
    return solo


def test_a_lost_laptop_is_replaced_without_reinstalling_nodes(started):
    started.file_key("yubikey")
    started.replace("laptop", "yubikey", "usb-1", "usb-2")
    started.release("1.0.1", "yubikey", "usb-1")
    assert TARGET in started.verify()
    assert "1.0.1" in started.verify()


def test_one_key_alone_releases_nothing(started):
    team = started.team
    team.add("stable", "1.0.1")
    started.sign("laptop")
    error = team.fails("publish", *team.dirs(), "--online-key", started.addresses["online"])
    assert "stable has 1 of 2" in error


def test_the_file_is_useless_without_its_passphrase(solo):
    solo.file_key("usb-1")
    path = solo.addresses["usb-1"]
    assert b"BEGIN ENCRYPTED PRIVATE KEY" in path.read_bytes()
    assert not (solo.keys / "usb-1.pem").exists()
    solo.team.start()
    solo.team.add("stable", "1.0.0")
    solo.passphrases[str(path)] = "AAAAA-AAAAA-AAAAA-AAAAA-AAAAA"
    error = solo.team.fails("sign", *solo.team.dirs(), "--key", path, "--yes")
    assert "cannot read private key" in error


@pytest.mark.parametrize(
    ("answers", "hint"),
    [
        (["", "AAAAA", "{passphrase}"], "Try again"),
        (["\x16", "{passphrase}"], "right click"),
        ([" \x1b{passphrase}\t"], ""),
    ],
)
def test_mistakes_with_a_passphrase_are_forgiven(started, monkeypatch, answers, hint):
    path = started.addresses["usb-1"]
    passphrase = started.passphrases[str(path)]
    typed = [answer.format(passphrase=passphrase) for answer in answers]
    monkeypatch.setattr("crust_release.terminal.getpass", lambda _: typed.pop(0))
    started.team.add("stable", "1.0.1")
    out = started.team.ok("sign", *started.team.dirs(), "--key", path, "--yes")
    assert hint in out
    assert "Signed: stable" in out
    assert not typed


@pytest.mark.parametrize(("last", "signed"), [("y", True), ("n", False)])
def test_pasted_text_is_no_answer_to_the_question(team, monkeypatch, last, signed):
    team.start()
    team.add("stable", "1.0.0")
    typed = ["uv run crust-release publish", "yikes", last]
    monkeypatch.setattr("builtins.input", lambda _: typed.pop(0))
    code, _, _ = team.run("sign", *team.dirs(), "--key", team.key("alice"))
    assert (code == 0) is signed
    assert not typed


def test_a_passphrase_may_be_typed_loosely(started):
    path = str(started.addresses["usb-1"])
    started.passphrases[path] = started.passphrases[path].lower().replace("-", " ")
    started.release("1.0.1", "usb-1", "usb-2")


def test_a_file_key_is_never_replaced(solo):
    solo.file_key("usb-1")
    before = solo.addresses["usb-1"].read_bytes()
    drive = solo.addresses["usb-1"].parent
    error = solo.team.fails("file-key", "usb-1", "--out", solo.keys, "--private", drive)
    assert "already exists" in error
    # Nor when only the public file is gone.
    (solo.keys / "usb-1.pub.json").unlink()
    error = solo.team.fails("file-key", "usb-1", "--out", solo.keys, "--private", drive)
    assert "already exists" in error
    assert solo.addresses["usb-1"].read_bytes() == before


def test_a_passphrase_is_shown_only_in_a_terminal(team):
    error = team.fails("file-key", "usb-1", "--out", team.base, "--private", team.base / "drive")
    assert "only in a terminal" in error
    assert not (team.base / "drive").exists()


@pytest.mark.skipif(WINDOWS, reason="needs a pseudo-terminal")
def test_a_passphrase_leaves_the_screen_and_is_confirmed(tmp_path):
    import pty

    pid, terminal = pty.fork()
    if pid == 0:
        command = [
            "file-key",
            "usb-1",
            "--out",
            str(tmp_path),
            "--private",
            str(tmp_path / "drive"),
        ]
        os.execv(sys.executable, [sys.executable, "-m", "crust_release.cli", *command])

    output = ""

    def read_until(text):
        nonlocal output
        start = len(output)
        while text not in output[start:]:
            output += os.read(terminal, 4096).decode()
        return output[start:]

    page = read_until("Press Enter when you have it")
    passphrase = re.search(r"(?:[2-9A-Z]{5}-){4}[2-9A-Z]{5}", page)[0]
    os.write(terminal, b"\n")
    read_until("confirm that you have it")
    os.write(terminal, b"WRONG\n")
    read_until("Press Enter to continue")
    assert not (tmp_path / "drive").exists()
    os.write(terminal, b"\n")
    read_until("Press Enter when you have it")
    os.write(terminal, b"\n")
    read_until("confirm that you have it")
    os.write(terminal, passphrase.lower().encode() + b"\n")
    read_until("Encrypted private key written")
    assert os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) == 0
    os.close(terminal)

    # Only the alternate screen ever held the passphrase.
    lasting = re.sub(r"\x1b\[\?1049h.*?\x1b\[\?1049l", "", output, flags=re.DOTALL)
    assert output.count(passphrase) == 2
    assert passphrase not in lasting
    assert passphrase.lower() not in lasting


@pytest.mark.skipif(not WINDOWS, reason="needs a Windows console")
def test_a_windows_console_can_hide_the_passphrase():
    check = "from crust_release.terminal import _understands_escapes as f; import sys; "
    check += "sys.exit(0 if sys.stdout.isatty() and f() else 3)"
    result = subprocess.run(
        [sys.executable, "-c", check], creationflags=subprocess.CREATE_NEW_CONSOLE, timeout=60
    )
    assert result.returncode == 0


def test_a_tpm_key_is_never_replaced(solo, store):
    solo.tpm_key("laptop", "--no-pin")
    public = solo.keys / "laptop.pub.json"
    before = public.read_text()
    public.unlink()
    error = solo.team.fails("tpm-key", "laptop", "--out", solo.keys, "--no-pin")
    assert "already holds a key named laptop" in error
    solo.team.ok("import-key", "laptop", "--out", solo.keys, "--key", "tpm:laptop")
    assert public.read_text() == before


def test_a_tpm_key_is_deleted_only_by_name(solo, store, monkeypatch):
    solo.tpm_key("laptop", "--no-pin")
    monkeypatch.setattr("builtins.input", lambda _: "y")
    assert "not deleted" in solo.team.fails("delete-tpm-key", "laptop")
    solo.team.ok("import-key", "copy", "--out", solo.keys, "--key", "tpm:laptop")

    monkeypatch.setattr("builtins.input", lambda _: "laptop")
    solo.team.ok("delete-tpm-key", "laptop")
    assert "no key named laptop" in solo.team.fails("delete-tpm-key", "laptop")


def test_paths_default_to_the_current_directory(solo, monkeypatch):
    team = solo.team
    monkeypatch.chdir(team.base)
    for name in ("alice", "bob", "carol"):
        assert team.key(name).exists()
    team.ok("init", "--profile", "profile.toml")
    for name in ("alice", "bob", "carol"):
        team.ok("sign", "--key", team.key(name), "--yes")
    team.ok("publish", "--online-key", team.key("online-1"))
    assert "Staged" not in team.ok("status")
    team.ok("test-key", "dave")
    assert team.key("dave").exists()


def test_a_missing_tpm_key_is_reported(solo, store):
    error = solo.team.fails("import-key", "eve", "--out", solo.keys, "--key", "tpm:eve")
    assert "no key named eve" in error


@pytest.mark.skipif(WINDOWS, reason="Windows has the interface")
def test_other_systems_say_that_they_cannot_use_a_tpm(solo):
    error = solo.team.fails("tpm-key", "laptop", "--out", solo.keys)
    assert "only on Windows" in error
    assert not (solo.keys / "laptop.pub.json").exists()
