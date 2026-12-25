"""A profile error must be found before anybody signs anything."""

import pytest


@pytest.mark.parametrize(
    ("old", "new", "message"),
    [
        ("threshold = 3", "threshold = 0", "threshold"),
        ("threshold = 3", "threshold = 4", "threshold"),
        ("threshold = 3", "threshold = true", "threshold"),
        ('keys = ["alice", "bob", "carol"]', 'keys = ["alice", "alice", "bob"]', "repeated"),
        ('carol = "keys/carol', 'carol = "keys/alice', "same key"),
        ('keys = ["alice", "bob", "carol"]', 'keys = ["alice", "bob", "mallory"]', "mallory"),
        ("[channels.stable-priority]", "[channels.hotfix]", "hotfix"),
        ("expires_days = 7", "expires_days = 0", "expires_days"),
        ("expires_days = 7", "expires_days = 7\nexpire_days = 1", "expire_days"),
        ("[roles.timestamp]", "[roles.timestamps]", "timestamp"),
    ],
)
def test_rejects_invalid_profile(team, old, new, message):
    profile = team.base / "profile.toml"
    text = profile.read_text()
    assert old in text
    profile.write_text(text.replace(old, new))
    assert message in team.fails("init", *team.dirs(), "--profile", profile)
    assert not team.staging.exists()


def test_online_roles_must_have_threshold_one(team):
    profile = team.base / "profile.toml"
    head, tail = profile.read_text().split("[roles.snapshot]")
    profile.write_text(
        head + "[roles.snapshot]" + tail.replace("threshold = 1", "threshold = 2", 1)
    )
    assert "snapshot" in team.fails("init", *team.dirs(), "--profile", profile)


def test_init_refuses_an_existing_repository(team):
    team.start()
    assert "already" in team.fails("init", *team.dirs(), "--profile", team.base / "profile.toml")
