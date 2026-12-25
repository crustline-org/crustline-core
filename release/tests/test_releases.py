"""Rules for what may be put into a channel."""

import json
from datetime import UTC, datetime, timedelta

import pytest

PRIORITY_ARGS = ("--min-supported-version", "1.0.0", "--enforce-after", "2027-06-01T00:00:00Z")


def release(team, channel, version, content=b"program", *extra):
    team.add(channel, version, content, *extra)
    for name in ("alice", "bob", "carol"):
        team.sign(name)
    team.publish()


@pytest.mark.parametrize("kind", ["MANDATORY", "CRITICAL"])
def test_urgent_types_need_the_priority_channel(team, kind):
    team.start()
    err = team.fails(*team.add_args("stable", "1.0.0", b"x", "--type", kind, *PRIORITY_ARGS))
    assert "stable-priority" in err


def test_priority_channel_does_not_carry_regular_releases(team):
    team.start()
    assert "REGULAR" in team.fails(*team.add_args("stable-priority", "1.0.0", b"x"))


def test_mandatory_release_needs_a_minimum_version_and_a_date(team):
    team.start()
    err = team.fails(*team.add_args("stable-priority", "1.0.0", b"x", "--type", "MANDATORY"))
    assert "--min-supported-version" in err


def description(team, channel, version):
    """The published description of a release, found the way a client finds it."""
    current = team.metadata("timestamp.json")["signed"]["meta"]["snapshot.json"]["version"]
    snapshot = team.metadata(f"{current}.snapshot.json")["signed"]["meta"]
    targets = team.metadata(f"{snapshot[f'{channel}.json']['version']}.{channel}.json")
    name = f"crustd-{version}.json"
    digest = targets["signed"]["targets"][f"{channel}/{name}"]["hashes"]["sha256"]
    return json.loads((team.repo / "targets" / channel / f"{digest}.{name}").read_bytes())


def test_mandatory_release_records_its_attributes(team):
    team.start()
    release(team, "stable-priority", "1.0.0", b"x", "--type", "MANDATORY", *PRIORITY_ARGS)
    assert description(team, "stable-priority", "1.0.0") == {
        "component": "crustd",
        "version": "1.0.0",
        "release": {
            "type": "MANDATORY",
            "min_supported_version": "1.0.0",
            "enforce_after": "2027-06-01T00:00:00Z",
        },
        "requires": {},
    }


def test_any_release_can_raise_the_minimum_secure_version(team):
    team.start()
    release(team, "stable", "1.2.0", b"x", "--min-secure-version", "1.1.0")
    requires = description(team, "stable", "1.2.0")["requires"]
    assert requires == {"min_secure_version": "1.1.0"}


def test_a_release_cannot_declare_itself_insecure(team):
    team.start()
    err = team.fails(*team.add_args("stable", "1.0.0", b"x", "--min-secure-version", "1.0.1"))
    assert "1.0.1" in err


def test_prerelease_precedes_its_release(team):
    team.start()
    err = team.fails(*team.add_args("stable", "1.0.0-rc.2", b"x", "--min-secure-version", "1.0.0"))
    assert "1.0.0" in err
    release(team, "stable", "1.0.0-rc.10", b"x", "--min-secure-version", "1.0.0-rc.9")


def test_platforms_share_one_description(team):
    team.start()
    other = team.base / "other"
    other.write_bytes(b"arm")
    release(team, "stable", "1.0.0", b"x", "--artifact", f"linux-aarch64={other}")
    assert sorted(team.metadata("2.stable.json")["signed"]["targets"]) == [
        "stable/crustd-1.0.0-linux-aarch64",
        "stable/crustd-1.0.0-linux-x86_64",
        "stable/crustd-1.0.0.json",
    ]


def test_ten_releases_for_three_platforms_fit(team):
    """The plan keeps this many releases, so their metadata has to stay small."""
    team.start()
    for number in range(10):
        extra = []
        for platform in ("linux-aarch64", "windows-x86_64"):
            build = team.base / f"{platform}-{number}"
            build.write_bytes(f"{platform} {number}".encode())
            extra += ["--artifact", f"{platform}={build}"]
        release(team, "stable", f"1.{number}.0", str(number).encode(), *extra)
    assert len(team.metadata("11.stable.json")["signed"]["targets"]) == 40


def test_dropping_a_version_removes_all_its_files(team):
    team.start()
    release(team, "stable", "1.0.0")
    release(team, "stable", "1.1.0", b"second", "--drop", "1.0.0")
    targets = team.metadata("3.stable.json")["signed"]["targets"]
    assert all("1.1.0" in path for path in targets)


@pytest.mark.parametrize("version", ["1.0", "01.0.0", "1.0.0/../x", "v1.0.0", ""])
def test_version_must_be_semantic(team, version):
    team.start()
    build = team.base / "build"
    build.write_bytes(b"x")
    err = team.fails(
        "add-release", *team.dirs(), "--channel", "stable", "--version", version,
        "--artifact", f"linux-x86_64={build}",
    )  # fmt: skip
    assert "version" in err


@pytest.mark.parametrize("channel", ["stable", "stable-priority"])
def test_a_version_is_released_only_once(team, channel):
    team.start()
    release(team, "stable", "1.0.0")
    extra = ("--type", "CRITICAL") if channel == "stable-priority" else ()
    assert "1.0.0" in team.fails(*team.add_args(channel, "1.0.0", b"other", *extra))


def test_earlier_releases_stay_available(team):
    team.start()
    release(team, "stable", "1.0.0")
    release(team, "stable", "1.1.0", b"second")
    assert len(team.metadata("3.stable.json")["signed"]["targets"]) == 4


def test_dropping_an_unknown_version_is_an_error(team):
    team.start()
    assert "9.9.9" in team.fails(*team.add_args("stable", "1.0.0", b"x", "--drop", "9.9.9"))


def test_role_that_outgrows_the_size_limit_is_refused(team):
    """Metadata has to pass through networks that stall large responses."""
    team.start()
    builds = []
    for i in range(60):
        build = team.base / f"build-{i}"
        build.write_bytes(bytes([i]))
        builds += ["--artifact", f"linux-arch{i}={build}"]
    err = team.fails(
        "add-release", *team.dirs(), "--channel", "stable", "--version", "1.0.0", *builds
    )
    assert "8192" in err


def test_unknown_channel_is_refused(team):
    team.start()
    assert "nightly" in team.fails(*team.add_args("nightly", "1.0.0", b"x"))


def expiry(document):
    return datetime.fromisoformat(document["signed"]["expires"])


def test_expiry_follows_the_profile(team):
    team.start()
    now = datetime.now(UTC)
    for name, days in {
        "1.root.json": 365,
        "1.targets.json": 180,
        "1.stable.json": 180,
        "1.snapshot.json": 90,
        "timestamp.json": 7,
    }.items():
        assert abs(expiry(team.metadata(name)) - now - timedelta(days=days)) < timedelta(minutes=5)


def test_refresh_renews_only_the_timestamp(team):
    team.start()
    before = {p.name: p.read_bytes() for p in (team.repo / "metadata").iterdir()}
    team.ok("refresh", "--repo", team.repo, "--online-key", team.key("online-2"))
    after = {p.name: p.read_bytes() for p in (team.repo / "metadata").iterdir()}
    assert before.keys() == after.keys()
    assert [n for n in before if before[n] != after[n]] == ["timestamp.json"]
    assert team.metadata("timestamp.json")["signed"]["version"] == 2


def test_refresh_needs_an_online_key(team):
    team.start()
    assert "timestamp" in team.fails(
        "refresh", "--repo", team.repo, "--online-key", team.key("alice")
    )


def test_verify_accepts_the_published_repository(team):
    team.start()
    release(team, "stable", "1.0.0")
    root = team.repo / "metadata/1.root.json"
    out = team.ok("verify", "--repo", team.repo, "--trusted-root", root)
    assert "stable/crustd-1.0.0-linux-x86_64" in out


def test_verify_finds_a_changed_file(team):
    team.start()
    release(team, "stable", "1.0.0")
    artifact = next((team.repo / "targets/stable").glob("*x86_64"))
    artifact.write_bytes(b"PROGRAM")
    root = team.repo / "metadata/1.root.json"
    assert "crustd-1.0.0" in team.fails("verify", "--repo", team.repo, "--trusted-root", root)


def test_verify_rejects_a_foreign_root(team, tmp_path):
    team.start()
    document = team.metadata("1.root.json")
    document["signatures"] = []
    foreign = tmp_path / "foreign.json"
    foreign.write_text(json.dumps(document))
    team.fails("verify", "--repo", team.repo, "--trusted-root", foreign)
