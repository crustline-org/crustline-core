//! What an updater accepts, from whom, and what it leaves behind.
//!
//! The repositories in `fixtures/` were signed around `now()`.

mod support;

use std::time::Duration;

use crust_updater::{Error, Installed, ReleaseKind, RepoId, Report, SourceStatus, Updater};
use jiff::{Timestamp, ToSpan};
use semver::Version;
use support::{Behaviour, Server, fixtures, unreachable};
use tempfile::TempDir;
use url::Url;

fn now() -> Timestamp {
    "2026-12-25T13:00:00Z".parse().unwrap()
}

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

struct Node {
    directory: TempDir,
    stall_timeout: Duration,
}

impl Node {
    fn new() -> Self {
        let node = Self {
            directory: tempfile::tempdir().unwrap(),
            // Long enough for a busy test machine. Nothing waits this long unless
            // a source really stalls.
            stall_timeout: Duration::from_secs(30),
        };
        let root = std::fs::read(fixtures().join("older/metadata/1.root.json")).unwrap();
        Updater::init(node.directory.path(), &root, &RepoId::of(&root)).unwrap();
        node
    }

    /// For tests in which a source stalls on purpose.
    fn impatient() -> Self {
        Self {
            stall_timeout: Duration::from_secs(2),
            ..Self::new()
        }
    }

    fn updater(&self, sources: &[&Url]) -> Updater {
        let sources = sources.iter().map(|&url| url.clone().into()).collect();
        Updater::open(self.directory.path(), sources)
            .unwrap()
            .platform("linux-x86_64")
            .stall_timeout(self.stall_timeout)
    }

    async fn check(&self, sources: &[&Url]) -> Result<Report, Error> {
        self.updater(sources).check(now()).await
    }

    async fn install(&self, sources: &[&Url], wanted: Option<&str>) -> Result<Installed, Error> {
        let wanted = wanted.map(version);
        let updater = self.updater(sources);
        let report = updater.check(now()).await?;
        updater.install(&report, wanted.as_ref()).await
    }

    fn installed(&self) -> Option<Version> {
        self.updater(&[]).installed().unwrap()
    }

    fn program(&self, version: &str) -> Option<Vec<u8>> {
        let path = format!("releases/{version}/crustd{}", std::env::consts::EXE_SUFFIX);
        std::fs::read(self.directory.path().join(path)).ok()
    }
}

async fn offered(fixture: &str) -> Vec<(String, ReleaseKind)> {
    let server = Server::honest(fixture).await;
    let report = Node::new().check(&[&server.url]).await.unwrap();
    // Shown by the test runner if the test fails.
    println!("refused channels: {:?}", report.rejected_channels);
    let releases = report.releases.iter();
    releases
        .map(|release| (release.version.to_string(), release.kind.clone()))
        .collect()
}

fn regular() -> (String, ReleaseKind) {
    ("1.0.0".into(), ReleaseKind::Regular)
}

fn critical() -> (String, ReleaseKind) {
    ("1.0.1".into(), ReleaseKind::Critical)
}

// Thresholds and roles (check K-8, experiment E7).

#[tokio::test]
async fn offers_correctly_signed_releases_newest_first() {
    assert_eq!(offered("newer").await, [critical(), regular()]);
}

#[tokio::test]
async fn accepts_two_signatures_of_three() {
    assert_eq!(
        offered("stable-two-signatures").await,
        [critical(), regular()]
    );
}

#[tokio::test]
async fn refuses_a_channel_with_one_signature_and_keeps_the_other() {
    let server = Server::honest("stable-one-signature").await;
    let report = Node::new().check(&[&server.url]).await.unwrap();
    assert_eq!(report.releases.len(), 1);
    assert_eq!(report.releases[0].version, version("1.0.1"));
    assert_eq!(report.rejected_channels.len(), 1);
    assert_eq!(report.rejected_channels[0].0, "stable");
}

#[tokio::test]
async fn counts_a_repeated_signature_once() {
    assert_eq!(offered("stable-repeated-signature").await, [critical()]);
}

#[tokio::test]
async fn refuses_an_urgent_release_below_its_own_threshold() {
    assert_eq!(offered("priority-two-signatures").await, [regular()]);
}

#[tokio::test]
async fn ignores_a_file_named_by_the_wrong_role() {
    assert_eq!(
        offered("stable-names-priority-file").await,
        [critical(), regular()]
    );
}

#[tokio::test]
async fn takes_the_release_type_from_the_path() {
    let releases = offered("stable-labelled-critical").await;
    assert_eq!(releases[0], ("1.0.2".into(), ReleaseKind::Regular));
}

#[tokio::test]
async fn refuses_one_key_under_two_identifiers() {
    let server = Server::honest("key-under-two-identifiers").await;
    let error = Node::new().check(&[&server.url]).await.unwrap_err();
    assert!(matches!(error, Error::NoCurrentSource(_)), "{error}");
}

#[tokio::test]
async fn offers_nothing_for_an_unsupported_platform() {
    let server = Server::honest("newer").await;
    let node = Node::new();
    let updater = node.updater(&[&server.url]).platform("plan9-mips");
    assert_eq!(updater.check(now()).await.unwrap().releases, []);
}

// The root of trust.

#[test]
fn init_refuses_a_root_with_another_repo_id() {
    let directory = tempfile::tempdir().unwrap();
    let root = std::fs::read(fixtures().join("older/metadata/1.root.json")).unwrap();
    let error = Updater::init(directory.path(), &root, &RepoId::of(b"other")).unwrap_err();
    assert!(matches!(error, Error::RepoIdMismatch { .. }), "{error}");
    assert!(Updater::open(directory.path(), vec![]).is_err());
}

#[test]
fn init_does_not_replace_an_existing_root() {
    let node = Node::new();
    let root = std::fs::read(fixtures().join("older/metadata/1.root.json")).unwrap();
    assert!(Updater::init(node.directory.path(), &root, &RepoId::of(&root)).is_err());
}

// Freshness and several sources.

#[tokio::test]
async fn expired_metadata_is_not_used_and_does_not_affect_the_installed_version() {
    let server = Server::honest("newer").await;
    let node = Node::new();
    node.install(&[&server.url], Some("1.0.0")).await.unwrap();
    let later = now() + (24 * 8).hours();
    let updater = node.updater(&[&server.url]);
    let error = updater.check(later).await.unwrap_err();
    drop(updater);
    let Error::NoCurrentSource(sources) = error else {
        panic!("{error}");
    };
    assert!(matches!(sources[0].1, SourceStatus::Expired));
    assert_eq!(node.installed(), Some(version("1.0.0")));
    assert_eq!(node.program("1.0.0").unwrap(), b"release 1.0.0\n");
}

#[tokio::test]
async fn a_source_that_lags_is_behind_not_malicious() {
    let old = Server::honest("older").await;
    let new = Server::honest("newer").await;
    for order in [[&old.url, &new.url], [&new.url, &old.url]] {
        let report = Node::new().check(&order).await.unwrap();
        assert_eq!(report.releases[0].version, version("1.0.1"));
        for (address, status) in &report.sources {
            let expected = if *address == new.url.clone().into() {
                SourceStatus::Current
            } else {
                SourceStatus::Behind
            };
            assert_eq!(*status, expected, "{address}");
        }
    }
}

#[tokio::test]
async fn does_not_go_back_to_older_metadata_in_a_later_run() {
    let old = Server::honest("older").await;
    let new = Server::honest("newer").await;
    let node = Node::new();
    node.check(&[&new.url]).await.unwrap();
    let error = node.check(&[&old.url]).await.unwrap_err();
    let Error::NoCurrentSource(sources) = error else {
        panic!("{error}");
    };
    assert_eq!(sources[0].1, SourceStatus::Behind);
}

#[tokio::test]
async fn unchanged_metadata_is_still_current_in_a_later_run() {
    let server = Server::honest("newer").await;
    let node = Node::new();
    node.check(&[&server.url]).await.unwrap();
    let report = node.check(&[&server.url]).await.unwrap();
    assert_eq!(report.sources[0].1, SourceStatus::Current);
    assert_eq!(report.releases.len(), 2);
}

#[tokio::test]
async fn endless_metadata_is_cut_off() {
    let endless = Server::start("newer", Behaviour::EndlessMetadata).await;
    let good = Server::honest("newer").await;
    let report = Node::new().check(&[&endless.url, &good.url]).await.unwrap();
    let SourceStatus::Rejected(reason) = &report.sources[0].1 else {
        panic!("{:?}", report.sources);
    };
    assert!(reason.contains("more than the expected"), "{reason}");
    assert_eq!(report.rejected_channels, []);
    assert_eq!(report.releases.len(), 2);
}

// Installation (experiment E8).

#[tokio::test]
async fn installs_from_an_independent_source_when_the_first_is_gone() {
    let gone = unreachable().await;
    let mirror = Server::honest("newer").await;
    let node = Node::new();
    let installed = node.install(&[&gone, &mirror.url], None).await.unwrap();
    assert_eq!(installed, Installed::New(version("1.0.1")));
    assert_eq!(node.installed(), Some(version("1.0.1")));
    assert_eq!(node.program("1.0.1").unwrap(), b"release 1.0.1\n");
}

#[cfg(unix)]
#[tokio::test]
async fn the_installed_program_is_executable() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::honest("newer").await;
    let node = Node::new();
    node.install(&[&server.url], None).await.unwrap();
    let program = node.directory.path().join("releases/1.0.1/crustd");
    assert_eq!(
        program.metadata().unwrap().permissions().mode() & 0o777,
        0o755
    );
}

#[tokio::test]
async fn a_bad_file_is_never_installed() {
    for (behaviour, expected) in [
        (
            Behaviour::ChangesFiles,
            "differs from its signed description",
        ),
        (Behaviour::StallsOnFiles, "no data arrived in time"),
        (Behaviour::EndlessFiles, "more than the expected"),
    ] {
        let server = Server::start("newer", behaviour).await;
        let node = Node::impatient();
        let error = node.install(&[&server.url], None).await.unwrap_err();
        let Error::Download {
            version: v,
            attempts,
        } = error
        else {
            panic!("{behaviour:?}: {error}");
        };
        assert_eq!(v, version("1.0.1"));
        assert!(attempts[0].1.contains(expected), "{attempts:?}");
        assert_eq!(node.installed(), None, "{behaviour:?}");
        assert_eq!(node.program("1.0.1"), None, "{behaviour:?}");
    }
}

#[tokio::test]
async fn takes_the_file_from_another_source_when_one_misbehaves() {
    for behaviour in [
        Behaviour::ChangesFiles,
        Behaviour::StallsOnFiles,
        Behaviour::EndlessFiles,
    ] {
        let bad = Server::start("newer", behaviour).await;
        let good = Server::honest("newer").await;
        let node = Node::impatient();
        node.install(&[&bad.url, &good.url], None).await.unwrap();
        assert!(bad.requested("/targets/"), "{behaviour:?}");
        assert_eq!(node.program("1.0.1").unwrap(), b"release 1.0.1\n");
    }
}

#[tokio::test]
async fn a_file_may_come_from_a_source_with_older_metadata() {
    let bad = Server::start("newer", Behaviour::ChangesFiles).await;
    let old = Server::honest("older").await;
    let node = Node::new();
    let sources = [&bad.url, &old.url];
    node.install(&sources, Some("1.0.0")).await.unwrap();
    assert_eq!(node.program("1.0.0").unwrap(), b"release 1.0.0\n");
}

#[tokio::test]
async fn installs_a_requested_version_and_then_a_newer_one() {
    let server = Server::honest("newer").await;
    let node = Node::new();
    node.install(&[&server.url], Some("1.0.0")).await.unwrap();
    assert_eq!(node.installed(), Some(version("1.0.0")));
    node.install(&[&server.url], None).await.unwrap();
    assert_eq!(node.installed(), Some(version("1.0.1")));
    assert!(node.program("1.0.0").is_some(), "the old version is kept");
}

#[tokio::test]
async fn refuses_to_go_back_to_an_older_version() {
    let server = Server::honest("newer").await;
    let node = Node::new();
    node.install(&[&server.url], None).await.unwrap();
    let error = node
        .install(&[&server.url], Some("1.0.0"))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Downgrade { .. }), "{error}");
    assert_eq!(node.installed(), Some(version("1.0.1")));
}

#[tokio::test]
async fn does_nothing_when_the_newest_version_is_installed() {
    let server = Server::honest("newer").await;
    let node = Node::new();
    node.install(&[&server.url], None).await.unwrap();
    let again = node.install(&[&server.url], None).await.unwrap();
    assert_eq!(again, Installed::AlreadyCurrent(version("1.0.1")));
}

#[tokio::test]
async fn an_unknown_version_is_reported_as_missing() {
    let server = Server::honest("newer").await;
    let error = Node::new()
        .install(&[&server.url], Some("9.9.9"))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotOffered(_)), "{error}");
}

#[tokio::test]
async fn replaces_files_left_by_an_interrupted_installation() {
    let server = Server::honest("newer").await;
    let node = Node::new();
    let leftover = node.directory.path().join("releases/1.0.1");
    std::fs::create_dir_all(&leftover).unwrap();
    std::fs::write(leftover.join("crustd"), b"release").unwrap();
    node.install(&[&server.url], None).await.unwrap();
    assert_eq!(node.program("1.0.1").unwrap(), b"release 1.0.1\n");
}

#[test]
fn a_damaged_state_file_is_an_error_not_an_empty_state() {
    let node = Node::new();
    let state = node.directory.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("active.0"), b"{").unwrap();
    assert!(node.updater(&[]).installed().is_err());
}

#[test]
fn only_one_updater_works_on_a_directory() {
    let node = Node::new();
    let _first = node.updater(&[]);
    let error = Updater::open(node.directory.path(), vec![]).unwrap_err();
    assert!(matches!(error, Error::Busy(_)), "{error}");
}

#[tokio::test]
async fn a_mandatory_release_is_not_skipped() {
    let server = Server::honest("newer").await;
    let node = Node::new();
    let updater = node.updater(&[&server.url]);
    let mut report = updater.check(now()).await.unwrap();
    let release = |text, kind| {
        let mut release = report.releases[0].clone();
        (release.version, release.kind) = (version(text), kind);
        release
    };
    let mandatory = || ReleaseKind::Mandatory {
        min_supported_version: version("1.0.0"),
        enforce_after: now(),
    };
    report.releases = vec![
        release("1.4.0", ReleaseKind::Regular),
        release("1.3.0", mandatory()),
        release("1.2.0", mandatory()),
        release("1.1.0", ReleaseKind::Regular),
        release("1.0.1", ReleaseKind::Critical),
    ];
    let candidates = || -> Vec<_> {
        let candidates = updater.candidates(&report).unwrap();
        candidates.iter().map(|r| r.version.to_string()).collect()
    };
    // The first installation may take any.
    assert_eq!(candidates().len(), 5);
    updater
        .install(&report, Some(&version("1.0.1")))
        .await
        .unwrap();
    assert_eq!(candidates(), ["1.2.0", "1.1.0"]);

    // One that failed here must not block the ones after it.
    let state = node.directory.path().join("state");
    std::fs::write(state.join("unfit"), r#"{"1.2.0": "it fails"}"#).unwrap();
    assert_eq!(candidates(), ["1.3.0", "1.1.0"]);
}

// Release descriptions.

async fn unusable(server: &Server) -> (Vec<String>, Vec<(String, String)>) {
    let report = Node::new().check(&[&server.url]).await.unwrap();
    let versions = report.releases.iter();
    let versions = versions.map(|release| release.version.to_string());
    (versions.collect(), report.unusable_releases)
}

#[tokio::test]
async fn a_release_with_an_unknown_requirement_is_not_offered() {
    let server = Server::honest("unknown-requirement").await;
    let (versions, unusable) = unusable(&server).await;
    assert_eq!(versions, ["1.0.1", "1.0.0"]);
    assert_eq!(unusable[0].0, "stable/crustd-1.0.2.json");
    assert!(unusable[0].1.contains("moon_phase"), "{unusable:?}");
}

#[tokio::test]
async fn a_description_of_another_release_is_not_used() {
    let server = Server::honest("wrong-description").await;
    let (versions, unusable) = unusable(&server).await;
    assert_eq!(versions, ["1.0.1", "1.0.0"]);
    assert_eq!(unusable.len(), 1);
}

#[tokio::test]
async fn a_description_must_be_listed_and_small() {
    for (fixture, reason) in [
        ("no-description", "it has no description"),
        ("oversized-description", "larger than 4096 bytes"),
    ] {
        let server = Server::honest(fixture).await;
        let (versions, unusable) = unusable(&server).await;
        assert_eq!(versions, ["1.0.1", "1.0.0"], "{fixture}");
        assert_eq!(unusable[0].0, "stable/crustd-1.0.2.json");
        assert!(unusable[0].1.contains(reason), "{unusable:?}");
    }
}

#[tokio::test]
async fn a_release_without_its_description_is_not_unrestricted() {
    for behaviour in [Behaviour::LacksDescriptions, Behaviour::ChangesDescriptions] {
        let server = Server::start("newer", behaviour).await;
        let (versions, unusable) = unusable(&server).await;
        assert!(versions.is_empty(), "{behaviour:?}: {versions:?}");
        assert_eq!(unusable.len(), 2, "{behaviour:?}");
    }
}

#[tokio::test]
async fn a_source_without_descriptions_is_replaced_by_another() {
    for behaviour in [Behaviour::LacksDescriptions, Behaviour::ChangesDescriptions] {
        let bad = Server::start("newer", behaviour).await;
        let good = Server::honest("newer").await;
        let sources = [&bad.url, &good.url];
        let report = Node::new().check(&sources).await.unwrap();
        assert_eq!(report.releases.len(), 2, "{behaviour:?}");
        assert_eq!(report.unusable_releases, []);
        assert!(matches!(report.sources[0].1, SourceStatus::Incomplete(_)));
        assert_eq!(report.sources[1].1, SourceStatus::Current);
    }
}

#[tokio::test]
async fn refuses_a_version_declared_insecure() {
    let server = Server::honest("raises-minimum").await;
    let node = Node::new();
    let error = node
        .install(&[&server.url], Some("1.0.0"))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Insecure { .. }), "{error}");
    node.install(&[&server.url], Some("1.0.1")).await.unwrap();
}

#[tokio::test]
async fn remembers_the_minimum_secure_version() {
    let node = Node::new();
    let raised = Server::honest("raises-minimum").await;
    node.check(&[&raised.url]).await.unwrap();

    // The description that set the minimum is withheld from now on.
    let later = Server::start("raises-minimum", Behaviour::LacksDescriptions).await;
    let updater = node.updater(&[&later.url]);
    assert!(updater.check(now()).await.unwrap().releases.is_empty());
    assert_eq!(
        updater.min_secure_version().unwrap(),
        Some(version("1.0.1"))
    );
}
