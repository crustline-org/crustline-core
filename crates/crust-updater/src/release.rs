//! How a release is described in the metadata of its channel.

use jiff::Timestamp;
use semver::Version;
use serde::Deserialize;

use crate::profile::is_priority;
use crate::tuf::Target;

pub(crate) const COMPONENT: &str = "crustd";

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

#[derive(Deserialize)]
struct Attributes {
    component: String,
    version: Version,
    platform: String,
    release: TypeAttributes,
}

#[derive(Deserialize)]
struct TypeAttributes {
    r#type: String,
    min_supported_version: Option<Version>,
    enforce_after: Option<Timestamp>,
}

impl Release {
    /// Interprets a file of `channel`, or returns `None` if it is not a release
    /// of the node for `platform` or is described in a way this version of the
    /// updater does not understand.
    pub(crate) fn from_target(channel: &str, platform: &str, target: Target) -> Option<Self> {
        let attributes: Attributes = serde_json::from_value(target.custom.clone()).ok()?;
        let Attributes {
            component,
            version,
            release,
            ..
        } = attributes;
        let expected_path = format!("{channel}/{component}-{version}-{platform}");
        if component != COMPONENT || attributes.platform != platform || target.path != expected_path
        {
            return None;
        }
        Some(Self {
            kind: release_kind(channel, release)?,
            version,
            channel: channel.to_owned(),
            target,
        })
    }
}

/// The path decides whether a release may be urgent, not its label: urgent
/// releases need the higher threshold of a priority channel.
fn release_kind(channel: &str, attributes: TypeAttributes) -> Option<ReleaseKind> {
    if !is_priority(channel) {
        return Some(ReleaseKind::Regular);
    }
    match attributes.r#type.as_str() {
        "CRITICAL" => Some(ReleaseKind::Critical),
        "MANDATORY" => Some(ReleaseKind::Mandatory {
            min_supported_version: attributes.min_supported_version?,
            enforce_after: attributes.enforce_after?,
        }),
        _ => None,
    }
}
