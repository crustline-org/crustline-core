//! How a release is laid out in its channel.
//!
//! Each release has one file per platform and one description that they share,
//! `<channel>/crustd-<version>.json`. The metadata lists all of them by size and
//! hash only.

use std::collections::BTreeMap;

use jiff::Timestamp;
use semver::Version;
use serde::Deserialize;

use crate::profile::is_priority;
use crate::tuf::Target;

pub(crate) const COMPONENT: &str = "crustd";

/// Descriptions are held in memory, and a source could make them slow to load.
pub(crate) const MAX_DESCRIPTION_BYTES: u64 = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReleaseKind {
    Regular,
    Mandatory {
        min_supported_version: Version,
        enforce_after: Timestamp,
    },
    Critical,
}

/// A verified release of the node for one platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub channel: String,
    pub kind: ReleaseKind,
    pub target: Target,
}

/// The files of one version as listed by a channel, not yet interpreted.
#[derive(Default)]
pub(crate) struct Listed {
    pub(crate) description: Option<Target>,
    /// The file for the platform in question.
    pub(crate) file: Option<Target>,
}

/// Finds the versions of the node among the files of `channel`.
pub(crate) fn listed(
    channel: &str,
    platform: &str,
    targets: Vec<Target>,
) -> BTreeMap<Version, Listed> {
    let prefix = format!("{channel}/{COMPONENT}-");
    let platform_suffix = format!("-{platform}");
    let mut versions: BTreeMap<Version, Listed> = BTreeMap::new();
    for target in targets {
        let Some(name) = target.path.strip_prefix(&prefix) else {
            continue;
        };
        if let Some(version) = parse_version(name.strip_suffix(".json")) {
            versions.entry(version).or_default().description = Some(target);
        } else if let Some(version) = parse_version(name.strip_suffix(&platform_suffix)) {
            versions.entry(version).or_default().file = Some(target);
        }
    }
    versions
}

fn parse_version(text: Option<&str>) -> Option<Version> {
    text?.parse().ok()
}

pub(crate) fn description_path(channel: &str, version: &Version) -> String {
    format!("{channel}/{COMPONENT}-{version}.json")
}

/// What a verified description says about its release.
#[derive(Debug)]
pub(crate) struct Description {
    pub(crate) kind: ReleaseKind,
    pub(crate) min_secure_version: Option<Version>,
}

#[derive(Deserialize)]
struct Document {
    component: String,
    version: Version,
    release: TypeAttributes,
    requires: Requirements,
}

#[derive(Deserialize)]
struct TypeAttributes {
    r#type: String,
    min_supported_version: Option<Version>,
    enforce_after: Option<Timestamp>,
}

/// A requirement that this updater does not know may be the one that makes the
/// release unsafe to install here, so it is an error rather than ignored.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Requirements {
    min_secure_version: Option<Version>,
}

impl Description {
    /// Reads the description of `version`, or says why the release is unusable.
    pub(crate) fn parse(channel: &str, version: &Version, content: &[u8]) -> Result<Self, String> {
        let document: Document = serde_json::from_slice(content)
            .map_err(|error| format!("its description is not understood: {error}"))?;
        if document.component != COMPONENT || document.version != *version {
            return Err("its description is about another release".to_owned());
        }
        Ok(Self {
            kind: release_kind(channel, document.release)?,
            min_secure_version: document.requires.min_secure_version,
        })
    }
}

/// The path decides whether a release may be urgent, not its label: urgent
/// releases need the higher threshold of a priority channel.
fn release_kind(channel: &str, attributes: TypeAttributes) -> Result<ReleaseKind, String> {
    if !is_priority(channel) {
        return Ok(ReleaseKind::Regular);
    }
    match (
        attributes.r#type.as_str(),
        attributes.min_supported_version,
        attributes.enforce_after,
    ) {
        ("CRITICAL", _, _) => Ok(ReleaseKind::Critical),
        ("MANDATORY", Some(min_supported_version), Some(enforce_after)) => {
            Ok(ReleaseKind::Mandatory {
                min_supported_version,
                enforce_after,
            })
        }
        ("MANDATORY", _, _) => Err("it is mandatory without a version or a date".to_owned()),
        (other, _, _) => Err(format!("{channel} does not carry {other:?} releases")),
    }
}
