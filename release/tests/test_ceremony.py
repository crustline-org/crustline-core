"""Signing thresholds, separate machines, and what a signer is shown."""

import hashlib
import json
import shutil

import pytest

VERSION = "1.0.0"
TARGET = "stable/crustd-1.0.0-linux-x86_64"


def test_first_publication_contains_every_role(team):
    team.start()
    names = {p.name for p in (team.repo / "metadata").iterdir()}
    assert names == {
        "1.root.json",
        "1.targets.json",
        "1.stable.json",
        "1.stable-priority.json",
        "1.snapshot.json",
        "timestamp.json",
    }


def test_each_channel_owns_one_directory_and_delegations_terminate(team):
    team.start()
    roles = team.metadata("1.targets.json")["signed"]["delegations"]["roles"]
    assert {r["name"]: r["paths"] for r in roles} == {
        "stable": ["stable/*"],
        "stable-priority": ["stable-priority/*"],
    }
    assert all(r["terminating"] for r in roles)


def test_repo_id_is_the_hash_of_the_first_root(team):
    team.start()
    root = (team.repo / "metadata/1.root.json").read_bytes()
    assert hashlib.sha256(root).hexdigest() in team.ok("status", *team.dirs())


def test_release_with_two_of_three_signatures_is_published(team):
    team.start()
    team.add("stable", VERSION)
    team.sign("alice")
    team.sign("carol")
    team.publish()
    assert TARGET in team.metadata("2.stable.json")["signed"]["targets"]
    digest = hashlib.sha256(b"program").hexdigest()
    published = team.repo / f"targets/stable/{digest}.crustd-1.0.0-linux-x86_64"
    assert published.read_bytes() == b"program"
    assert not team.staging.exists()


def test_release_with_one_signature_is_refused(team):
    team.start()
    before = team.metadata("timestamp.json")
    team.add("stable", VERSION)
    team.sign("alice")
    err = team.fails(*team.publish_args())
    assert "stable" in err
    assert "1 of 2" in err
    assert team.metadata("timestamp.json") == before
    assert not (team.repo / "metadata/2.stable.json").exists()


def test_the_same_person_signing_twice_counts_once(team):
    team.start()
    team.add("stable", VERSION)
    team.sign("alice")
    team.sign("alice")
    assert "1 of 2" in team.fails(*team.publish_args())


def test_priority_release_needs_its_own_threshold(team):
    team.start()
    team.add("stable-priority", "1.0.1", b"fix", "--type", "CRITICAL")
    team.sign("alice")
    team.sign("bob")
    assert "2 of 3" in team.fails(*team.publish_args())
    team.sign("carol")
    team.publish()


def test_key_outside_the_role_cannot_sign(team):
    team.start()
    team.add("stable", VERSION)
    err = team.fails("sign", *team.dirs(), "--key", team.key("online-1"), "--yes")
    assert "not allowed" in err


def test_two_people_sign_on_separate_machines(team):
    team.start()
    team.add("stable", VERSION)
    alice = team.copy_staging("alice-staging")
    bob = team.copy_staging("bob-staging")
    team.sign("alice", staging=alice)
    team.sign("bob", staging=bob)
    team.ok("merge", *team.dirs(), "--from", alice)
    team.ok("merge", *team.dirs(), "--from", bob)
    team.publish()


def test_merge_refuses_a_different_release(team):
    team.start()
    team.add("stable", VERSION)
    other = team.copy_staging("other")
    document = json.loads((other / "metadata/stable.json").read_text())
    document["signed"]["targets"][TARGET]["length"] += 1
    (other / "metadata/stable.json").write_text(json.dumps(document))
    assert "differs" in team.fails("merge", *team.dirs(), "--from", other)


def test_merge_refuses_an_invalid_signature(team):
    team.start()
    team.add("stable", VERSION)
    other = team.copy_staging("other")
    team.sign("alice", staging=other)
    path = other / "metadata/stable.json"
    document = json.loads(path.read_text())
    keys = team.metadata("1.targets.json")["signed"]["delegations"]["keys"]
    alice = document["signatures"][0]["keyid"]
    document["signatures"][0]["keyid"] = next(k for k in keys if k != alice)
    path.write_text(json.dumps(document))
    assert "signature" in team.fails("merge", *team.dirs(), "--from", other)


def test_review_shows_what_will_be_signed(team):
    team.init()
    first = team.ok("review", *team.dirs())
    for expected in ("root", "2 of 3", "alice", "bob", "carol", "stable/*"):
        assert expected in first
    for name in ("alice", "bob", "carol"):
        team.sign(name)
    team.publish()

    team.add("stable", VERSION)
    release = team.ok("review", *team.dirs())
    assert hashlib.sha256(b"program").hexdigest() in release
    for expected in ("stable", "version 1 -> 2", TARGET, "REGULAR", "7 bytes"):
        assert expected in release


def test_review_shows_removed_releases(team):
    team.start()
    team.add("stable", VERSION)
    team.sign("alice")
    team.sign("bob")
    team.publish()
    team.add("stable", "1.0.1", b"next", "--drop", VERSION)
    assert f"- {TARGET}" in team.ok("review", *team.dirs())


def test_review_escapes_control_characters(team):
    """A staged file comes from somebody else and must not repaint the terminal."""
    team.start()
    team.add("stable", VERSION)
    path = team.staging / "metadata/stable.json"
    document = json.loads(path.read_text())
    document["signed"]["targets"][TARGET]["custom"] = {"note": "\x1b[2Jsafe"}
    path.write_text(json.dumps(document))
    code, out, err = team.run("review", *team.dirs())
    assert "\x1b" not in out + err
    assert code == 1


def test_signing_without_confirmation_changes_nothing(team, monkeypatch):
    team.start()
    team.add("stable", VERSION)
    before = (team.staging / "metadata/stable.json").read_bytes()
    monkeypatch.setattr("builtins.input", lambda _: "n")
    team.fails("sign", *team.dirs(), "--key", team.key("alice"))
    assert (team.staging / "metadata/stable.json").read_bytes() == before


def test_signer_compares_the_release_with_their_own_build(team):
    team.start()
    team.add("stable", VERSION)
    mine = team.base / "my-build"
    mine.write_bytes(b"program")
    assert "matches your build" in team.sign("alice", "--built", f"{TARGET}={mine}")


def test_signing_stops_when_the_own_build_differs(team):
    team.start()
    team.add("stable", VERSION)
    mine = team.base / "my-build"
    mine.write_bytes(b"PROGRAM")
    err = team.fails(
        "sign", *team.dirs(), "--key", team.key("alice"), "--yes", "--built", f"{TARGET}={mine}"
    )
    assert "differs" in err
    assert not json.loads((team.staging / "metadata/stable.json").read_text())["signatures"]


def test_signer_is_told_when_no_build_was_compared(team):
    team.start()
    team.add("stable", VERSION)
    assert "not compared" in team.sign("alice")


def test_altered_staged_file_is_refused(team):
    team.start()
    team.add("stable", VERSION)
    team.sign("alice")
    team.sign("bob")
    artifact = next((team.staging / "targets/stable").glob("*x86_64"))
    artifact.write_bytes(b"PROGRAM")
    assert "crustd-1.0.0" in team.fails(*team.publish_args())
    assert not (team.repo / "metadata/2.stable.json").exists()


@pytest.mark.parametrize("name", ["alice", "bob"])
def test_online_holder_must_hold_an_online_key(team, name):
    team.start()
    team.add("stable", VERSION)
    team.sign("alice")
    team.sign("bob")
    err = team.fails("publish", *team.dirs(), "--online-key", team.key(name))
    assert "snapshot" in err


def test_staged_role_cannot_point_into_another_channel(team):
    """The type of a release follows from its path, so paths are not negotiable."""
    team.start()
    team.add("stable", VERSION)
    path = team.staging / "metadata/stable.json"
    document = json.loads(path.read_text())
    targets = document["signed"]["targets"]
    targets["stable-priority/crustd-1.0.0-linux-x86_64"] = targets.pop(TARGET)
    path.write_text(json.dumps(document))
    err = team.fails("sign", *team.dirs(), "--key", team.key("alice"), "--yes")
    assert "stable-priority/" in err


def test_staging_from_an_older_state_is_refused(team):
    team.start()
    team.add("stable", VERSION)
    stale = team.copy_staging("stale")
    team.sign("alice")
    team.sign("bob")
    team.publish()
    shutil.copytree(stale, team.staging)
    assert "version" in team.fails("review", *team.dirs())


def edit_staged(team, role, change):
    path = team.staging / f"metadata/{role}.json"
    document = json.loads(path.read_text())
    change(document["signed"])
    path.write_text(json.dumps(document))


def test_review_shows_key_identifiers(team):
    """The owner names come from whoever staged the root, the identifiers do not."""
    team.init()
    keyid = json.loads((team.base / "keys/alice.pub.json").read_text())["keyid"]
    assert f"alice {keyid[:16]}" in team.ok("review", *team.dirs())


def test_owner_name_cannot_repaint_the_terminal(team):
    team.init()

    def rename(signed):
        for key in signed["keys"].values():
            key["x-crustline-owner"] = "\x1b[2Jalice"

    edit_staged(team, "root", rename)
    _, out, err = team.run("review", *team.dirs())
    assert "\x1b" not in out + err


@pytest.mark.parametrize("role", ["root", "targets"])
def test_one_key_cannot_count_twice_under_two_identifiers(team, role):
    team.init()

    def duplicate(signed):
        holder = signed if role == "root" else signed["delegations"]
        keyid = next(iter(holder["keys"]))
        holder["keys"]["f" * 64] = holder["keys"][keyid]
        roles = holder["roles"].values() if role == "root" else holder["roles"]
        for definition in roles:
            definition["keyids"].append("f" * 64)

    edit_staged(team, role, duplicate)
    assert "identifier" in team.fails("review", *team.dirs())


def test_signing_without_a_terminal_changes_nothing(team, monkeypatch):
    team.start()
    team.add("stable", VERSION)

    def no_terminal(_):
        raise EOFError

    monkeypatch.setattr("builtins.input", no_terminal)
    assert "not signed" in team.fails("sign", *team.dirs(), "--key", team.key("alice"))


DESCRIPTION = "stable/crustd-1.0.0.json"


def replace_description(team, content: bytes):
    """Swap the staged description and make the metadata agree with it."""
    folder = team.staging / "targets/stable"
    (old,) = folder.glob("*.json")
    old.unlink()
    digest = hashlib.sha256(content).hexdigest()
    (folder / f"{digest}.crustd-1.0.0.json").write_bytes(content)

    def describe(signed):
        signed["targets"][DESCRIPTION] = {"length": len(content), "hashes": {"sha256": digest}}

    edit_staged(team, "stable", describe)


@pytest.mark.parametrize(
    "change",
    [
        lambda d: d.update(note="unknown"),
        lambda d: d["release"].update(type="CRITICAL"),
        lambda d: d.update(version="1.0.1"),
        lambda d: d["requires"].update(min_secure_version="9.0.0"),
        lambda d: d.pop("release"),
    ],
)
def test_signer_is_not_asked_to_sign_a_wrong_description(team, change):
    team.start()
    team.add("stable", VERSION)
    (path,) = (team.staging / "targets/stable").glob("*.json")
    document = json.loads(path.read_text())
    change(document)
    replace_description(team, json.dumps(document, sort_keys=True).encode())
    err = team.fails("sign", *team.dirs(), "--key", team.key("alice"), "--yes")
    assert "crustd-1.0.0.json" in err


def test_release_without_a_description_is_refused(team):
    team.start()
    team.add("stable", VERSION)
    edit_staged(team, "stable", lambda signed: signed["targets"].pop(DESCRIPTION))
    assert "no description" in team.fails("review", *team.dirs())


def test_description_without_files_is_refused(team):
    team.start()
    team.add("stable", VERSION)
    edit_staged(team, "stable", lambda signed: signed["targets"].pop(TARGET))
    assert "no files" in team.fails("review", *team.dirs())


def test_changed_description_needs_a_new_signature(team):
    team.start()
    team.add("stable", VERSION)
    team.sign("alice")
    team.sign("bob")
    (path,) = (team.staging / "targets/stable").glob("*.json")
    path.write_bytes(path.read_bytes().replace(b"REGULAR", b"regular"))
    assert "crustd-1.0.0.json" in team.fails(*team.publish_args())


def test_review_shows_the_minimum_secure_version(team):
    team.start()
    team.add("stable", VERSION, b"program", "--min-secure-version", "0.9.0")
    assert "below 0.9.0" in team.ok("review", *team.dirs())
