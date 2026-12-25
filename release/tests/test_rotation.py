"""Replacing keys, changing thresholds and renewing metadata before it expires."""

import json
import shutil

import pytest

from crust_release.repository import Repository

TARGET = "stable/crustd-1.0.0-linux-x86_64"


@pytest.fixture
def started(team):
    team.start()
    team.add("stable", "1.0.0")
    team.sign("alice")
    team.sign("bob")
    team.publish()
    for name in ("dave", "online-3"):
        team.ok("test-key", name, "--out", team.base / "keys")
    return team


def change_keys(team):
    return ["change-keys", *team.dirs(), "--profile", team.base / "profile.toml"]


def verify(team):
    return team.ok("verify", "--repo", team.repo, "--trusted-root", team.base / "first-root.json")


def keep_first_root(team):
    shutil.copy(team.repo / "metadata/1.root.json", team.base / "first-root.json")


def test_replaced_key_loses_its_place(started):
    team = started
    keep_first_root(team)
    team.replace_key("carol", "dave")
    review = team.ok(*change_keys(team))
    assert "- carol" in review
    assert "+ dave" in review
    for name in ("alice", "bob", "dave"):
        team.sign(name)
    team.publish()

    # A client that knows only the first root follows the change.
    assert TARGET in verify(team)
    team.add("stable", "1.0.1")
    error = team.fails("sign", *team.dirs(), "--key", team.key("carol"), "--yes")
    assert "not allowed" in error
    team.sign("alice")
    team.sign("dave")
    team.publish()
    assert "1.0.1" in verify(team)


def test_new_keys_alone_cannot_take_over(started):
    team = started
    for old, new in (("bob", "dave"), ("carol", "erin")):
        if new == "erin":
            team.ok("test-key", "erin", "--out", team.base / "keys")
        team.replace_key(old, new)
    team.ok(*change_keys(team))
    for name in ("alice", "dave", "erin"):
        team.sign(name)
    error = team.fails(*team.publish_args())
    assert "previous keys: 1 of 2" in error
    team.sign("bob")
    team.publish()


def test_old_keys_alone_cannot_appoint_absent_ones(started):
    team = started
    for old, new in (("bob", "dave"), ("carol", "online-3")):
        team.replace_key(old, new)
    team.ok(*change_keys(team))
    team.sign("alice")
    team.sign("bob")
    team.sign("carol")
    error = team.fails(*team.publish_args())
    assert "new keys: 1 of 2" in error


def test_online_key_is_replaced_at_once(started):
    team = started
    team.replace_key("online-1", "online-3")
    team.ok(*change_keys(team))
    assert {path.name for path in (team.staging / "metadata").iterdir()} == {"root.json"}
    team.sign("alice")
    team.sign("bob")
    assert "not allowed" in team.fails(*team.publish_args())
    team.publish("online-3")
    refresh = ["refresh", "--repo", team.repo, "--online-key"]
    assert "not allowed" in team.fails(*refresh, team.key("online-1"))
    team.ok(*refresh, team.key("online-2"))


def test_threshold_of_one_channel_can_change(started):
    team = started
    head, channel = (team.base / "profile.toml").read_text().split("[channels.stable]")
    channel = channel.replace("threshold = 2", "threshold = 3", 1)
    (team.base / "profile.toml").write_text(f"{head}[channels.stable]{channel}")
    review = team.ok(*change_keys(team))
    assert "2 of 3 -> 3 of 3" in review
    staged = {path.name for path in (team.staging / "metadata").iterdir()}
    assert staged == {"targets.json", "stable.json"}
    team.sign("alice")
    team.sign("bob")
    assert "stable has 2 of 3" in team.fails(*team.publish_args())
    team.sign("carol")
    team.publish()


def test_unchanged_profile_is_refused(started):
    assert "changes nothing" in started.fails(*change_keys(started))


def test_channels_cannot_be_added_or_removed(started):
    team = started
    text = (team.base / "profile.toml").read_text()
    (team.base / "profile.toml").write_text(text.split("[channels.stable-priority]")[0])
    assert "same channels" in team.fails(*change_keys(team))


def test_renewal_changes_only_the_date(started):
    team = started
    keep_first_root(team)
    before = Repository(team.repo).load()
    team.ok("renew", *team.dirs(), "--role", "root", "--role", "targets", "--role", "stable")
    team.sign("alice")
    team.sign("carol")
    team.publish()
    after = Repository(team.repo).load()
    for role in ("root", "targets", "stable"):
        old, new = before.roles[role].signed, after.roles[role].signed
        assert new.version == old.version + 1
        assert new.expires >= old.expires
        old.version, old.expires = new.version, new.expires
        assert old == new
    assert after.roles["stable-priority"].signed.version == 1
    assert TARGET in verify(team)


def test_changed_root_that_leaves_targets_unsigned_is_refused(started):
    """Someone edits the staging so that the published targets lose their signers."""
    team = started
    team.replace_key("carol", "dave")
    team.replace_key("bob", "online-3")
    team.ok(*change_keys(team))
    (team.staging / "metadata/targets.json").unlink()
    error = team.fails("review", *team.dirs())
    assert "targets" in error


def test_staged_root_with_a_foreign_key_identifier_is_refused(started):
    team = started
    team.replace_key("carol", "dave")
    team.ok(*change_keys(team))
    path = team.staging / "metadata/root.json"
    document = json.loads(path.read_bytes())
    keys = document["signed"]["keys"]
    first, second = list(keys)[:2]
    keys[first] = keys[second]
    path.write_text(json.dumps(document))
    assert "identifier" in team.fails("review", *team.dirs())


def test_signatures_for_a_change_can_be_merged(started):
    team = started
    team.replace_key("carol", "dave")
    team.ok(*change_keys(team))
    copies = {name: team.copy_staging(f"{name}-staging") for name in ("alice", "carol", "dave")}
    for name, copy in copies.items():
        team.sign(name, staging=copy)
        team.ok("merge", *team.dirs(), "--from", copy)
    # Carol may still approve the new root, but nothing else.
    signed = json.loads((team.staging / "metadata/root.json").read_bytes())["signatures"]
    assert len(signed) == 3
    team.sign("bob")
    team.publish()
