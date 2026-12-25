//! Whether a player's game fits a server, following section 7.3 of the
//! architecture plan.
//!
//! The server publishes a [`Descriptor`], and the game of the player has a
//! [`Setup`]. A field that either side leaves out makes the result unknown, and
//! unknown is not compatible.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::cbor::Value;

/// Longest text in a descriptor, in bytes.
const MAX_TEXT: usize = 64;
/// Longest list in a descriptor.
const MAX_LIST: usize = 16;

/// What a server needs from the game of a player.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Descriptor {
    /// The multiplayer engine, such as `org.example.engine`.
    pub engine: Option<String>,
    pub protocol: Option<Protocol>,
    /// The builds of the game that can connect.
    pub builds: Vec<String>,
    pub component: Option<Component>,
    /// What the game of the player has to support.
    pub capabilities: BTreeSet<String>,
    pub adapter: Option<Adapter>,
}

/// The versions of the network protocol of the game that the server speaks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Protocol {
    pub name: String,
    pub min: u32,
    pub max: u32,
}

/// Something the player has to install, such as a multiplayer client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    pub name: String,
    pub min: Version,
    #[serde(default)]
    pub max: Option<Version>,
}

/// The code that connects the game to Crustline. A game that contains the
/// library is its own adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adapter {
    pub id: String,
    /// Changes when old and new versions no longer understand each other.
    pub api: u32,
    pub min: Version,
    /// Key of the publisher, 64 hexadecimal digits.
    pub publisher: String,
}

/// What the player has. Usually a file that comes with the game.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Setup {
    pub game: Option<String>,
    pub engine: Option<String>,
    pub protocol: Option<SpokenProtocol>,
    pub build: Option<String>,
    /// Installed components and their versions.
    pub components: BTreeMap<String, Version>,
    pub capabilities: BTreeSet<String>,
    pub adapters: Vec<InstalledAdapter>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpokenProtocol {
    pub name: String,
    pub version: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledAdapter {
    pub id: String,
    pub api: u32,
    pub version: Version,
    pub publisher: String,
}

/// Three numbers, such as `1.4.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

impl FromStr for Version {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let numbers: Option<Vec<u32>> = text.split('.').map(|part| part.parse().ok()).collect();
        match numbers.as_deref() {
            Some([major, minor, patch]) => Ok(Self(*major, *minor, *patch)),
            _ => Err("a version consists of three numbers, such as 1.4.0"),
        }
    }
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(de::Error::custom)
    }
}

/// What the comparison found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Findings {
    /// Reasons, for people.
    pub incompatible: Vec<String>,
    /// Names of the fields that could not be compared.
    pub unknown: Vec<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Compatible,
    Incompatible,
    Unknown,
}

impl Findings {
    pub fn verdict(&self) -> Verdict {
        if !self.incompatible.is_empty() {
            Verdict::Incompatible
        } else if !self.unknown.is_empty() {
            Verdict::Unknown
        } else {
            Verdict::Compatible
        }
    }

    fn check(&mut self, field: &'static str, outcome: Option<Result<(), String>>) {
        match outcome {
            None => self.unknown.push(field),
            Some(Err(reason)) => self.incompatible.push(reason),
            Some(Ok(())) => {}
        }
    }
}

/// Compares the game of a player with a server. `game` is the game that the
/// server has announced.
pub fn compare(game: &str, server: &Descriptor, player: &Setup) -> Findings {
    let mut findings = Findings::default();
    findings.check("game", same("game", Some(game), player.game.as_deref()));
    let engine = same("engine", server.engine.as_deref(), player.engine.as_deref());
    findings.check("engine", engine);
    findings.check("protocol", check_protocol(server, player));
    findings.check("builds", check_build(server, player));
    findings.check("component", check_component(server, player));
    for capability in server.capabilities.difference(&player.capabilities) {
        let reason = format!("the server needs {capability:?}, which this game does not support");
        findings.incompatible.push(reason);
    }
    findings.check("adapter", check_adapter(server, player));
    findings
}

type Outcome = Option<Result<(), String>>;

fn expect(is_met: bool, reason: impl FnOnce() -> String) -> Outcome {
    Some(if is_met { Ok(()) } else { Err(reason()) })
}

fn same(what: &str, server: Option<&str>, player: Option<&str>) -> Outcome {
    let (server, player) = (server?, player?);
    expect(server == player, || {
        format!("the server has the {what} {server:?}, not {player:?}")
    })
}

fn check_protocol(server: &Descriptor, player: &Setup) -> Outcome {
    let Protocol { name, min, max } = server.protocol.as_ref()?;
    let own = player.protocol.as_ref()?;
    let is_met = own.name == *name && (*min..=*max).contains(&own.version);
    expect(is_met, || {
        let SpokenProtocol { name: own, version } = own;
        format!("the server speaks {name:?} {min} to {max}, not {own:?} {version}")
    })
}

fn check_build(server: &Descriptor, player: &Setup) -> Outcome {
    let own = player.build.as_ref()?;
    if server.builds.is_empty() {
        return None;
    }
    expect(server.builds.contains(own), || {
        format!("the server does not accept the build {own:?}")
    })
}

fn check_component(server: &Descriptor, player: &Setup) -> Outcome {
    let Component { name, min, max } = server.component.as_ref()?;
    let Some(own) = player.components.get(name) else {
        return Some(Err(format!("{name:?} is not installed")));
    };
    let is_met = own >= min && max.is_none_or(|max| *own <= max);
    expect(is_met, || match max {
        Some(max) => format!("the server needs {name:?} {min} to {max}, not {own}"),
        None => format!("the server needs {name:?} {min} or newer, not {own}"),
    })
}

fn check_adapter(server: &Descriptor, player: &Setup) -> Outcome {
    let wanted = server.adapter.as_ref()?;
    let mut installed = player.adapters.iter();
    let own = installed.find(|adapter| adapter.id == wanted.id)?;
    let Adapter { id, api, min, .. } = wanted;
    if own.publisher != wanted.publisher {
        return Some(Err(format!("the adapter {id:?} is from another publisher")));
    }
    let is_met = own.api == *api && own.version >= *min;
    expect(is_met, || {
        let InstalledAdapter {
            api: own, version, ..
        } = own;
        format!("the adapter {id:?} has the version {version} (API {own}), not {min} (API {api})")
    })
}

impl Descriptor {
    /// Whether it is small enough to publish and makes sense.
    pub fn check(&self) -> Result<(), &'static str> {
        let protocol = self.protocol.iter().map(|protocol| &protocol.name);
        let component = self.component.iter().map(|component| &component.name);
        let adapter = self.adapter.iter().map(|adapter| &adapter.id);
        let mut texts = (self.engine.iter().chain(protocol).chain(component))
            .chain(adapter)
            .chain(&self.builds)
            .chain(&self.capabilities);
        if !texts.all(|text| (1..=MAX_TEXT).contains(&text.len())) {
            return Err("each text in the descriptor has 1 to 64 bytes");
        }
        if self.builds.len() > MAX_LIST || self.capabilities.len() > MAX_LIST {
            return Err("each list in the descriptor has at most 16 items");
        }
        if (self.protocol.iter()).any(|protocol| protocol.min > protocol.max) {
            return Err("the lowest protocol version is above the highest");
        }
        let is_key = |text: &str| {
            let is_digit = |c| matches!(c, '0'..='9' | 'a'..='f');
            text.len() == 64 && text.chars().all(is_digit)
        };
        if (self.adapter.iter()).any(|adapter| !is_key(&adapter.publisher)) {
            return Err("the publisher of the adapter is a key of 64 lowercase hexadecimal digits");
        }
        Ok(())
    }

    pub fn to_value(&self) -> Value {
        let list = |texts: &mut dyn Iterator<Item = &String>| {
            Value::Array(texts.map(Value::text).collect())
        };
        let version = |version: &Version| Value::text(version.to_string());
        let or_null = |value: Option<Value>| value.unwrap_or(Value::Null);
        Value::fields([
            (0, or_null(self.engine.as_ref().map(Value::text))),
            (
                1,
                or_null(self.protocol.as_ref().map(|protocol| {
                    Value::Array(vec![
                        Value::text(&protocol.name),
                        Value::Uint(protocol.min.into()),
                        Value::Uint(protocol.max.into()),
                    ])
                })),
            ),
            (2, list(&mut self.builds.iter())),
            (
                3,
                or_null(self.component.as_ref().map(|component| {
                    Value::Array(vec![
                        Value::text(&component.name),
                        version(&component.min),
                        or_null(component.max.as_ref().map(version)),
                    ])
                })),
            ),
            (4, list(&mut self.capabilities.iter())),
            (
                5,
                or_null(self.adapter.as_ref().map(|adapter| {
                    Value::Array(vec![
                        Value::text(&adapter.id),
                        Value::Uint(adapter.api.into()),
                        version(&adapter.min),
                        Value::text(&adapter.publisher),
                    ])
                })),
            ),
        ])
    }

    /// Reads a descriptor. What this version does not understand is left out,
    /// which makes the result of a comparison unknown.
    pub fn from_value(value: &Value) -> Self {
        let Value::Map(entries) = value else {
            return Self::default();
        };
        let field = |key| {
            let mut entries = entries.iter();
            let entry = entries.find(|(found, _)| *found == Value::Uint(key));
            entry.map_or(&Value::Null, |(_, value)| value)
        };
        let texts = |value: &Value| -> Option<Vec<String>> {
            let Value::Array(items) = value else {
                return None;
            };
            items.iter().map(text).collect()
        };
        // An unreadable demand must not get lost.
        let unreadable = || BTreeSet::from(["(unreadable)".into()]);
        let descriptor = Self {
            engine: text(field(0)),
            protocol: read_protocol(field(1)),
            builds: texts(field(2)).unwrap_or_default(),
            component: read_component(field(3)),
            capabilities: texts(field(4))
                .map_or_else(unreadable, |texts| texts.into_iter().collect()),
            adapter: read_adapter(field(5)),
        };
        match descriptor.check() {
            Ok(()) => descriptor,
            Err(_) => Self::default(),
        }
    }
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::Text(text) => Some(text.clone()),
        _ => None,
    }
}

fn number(value: &Value) -> Option<u32> {
    match value {
        Value::Uint(number) => (*number).try_into().ok(),
        _ => None,
    }
}

fn version(value: &Value) -> Option<Version> {
    text(value)?.parse().ok()
}

fn read_protocol(value: &Value) -> Option<Protocol> {
    let Value::Array(items) = value else {
        return None;
    };
    let [name, min, max] = items.as_slice() else {
        return None;
    };
    Some(Protocol {
        name: text(name)?,
        min: number(min)?,
        max: number(max)?,
    })
}

fn read_component(value: &Value) -> Option<Component> {
    let Value::Array(items) = value else {
        return None;
    };
    let [name, min, max] = items.as_slice() else {
        return None;
    };
    Some(Component {
        name: text(name)?,
        min: version(min)?,
        max: match max {
            Value::Null => None,
            max => Some(version(max)?),
        },
    })
}

fn read_adapter(value: &Value) -> Option<Adapter> {
    let Value::Array(items) = value else {
        return None;
    };
    let [id, api, min, publisher] = items.as_slice() else {
        return None;
    };
    Some(Adapter {
        id: text(id)?,
        api: number(api)?,
        min: version(min)?,
        publisher: text(publisher)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cbor;

    const GAME: &str = "org.example.game";

    type Change<T> = fn(&mut T);

    fn server() -> Descriptor {
        Descriptor {
            engine: Some("engine".into()),
            protocol: Some(Protocol {
                name: "wire".into(),
                min: 3,
                max: 5,
            }),
            builds: vec!["100".into(), "101".into()],
            component: Some(Component {
                name: "client".into(),
                min: Version(1, 2, 0),
                max: Some(Version(2, 0, 0)),
            }),
            capabilities: BTreeSet::from(["voice/1".into()]),
            adapter: Some(Adapter {
                id: "adapter".into(),
                api: 1,
                min: Version(1, 0, 0),
                publisher: "ab".repeat(32),
            }),
        }
    }

    fn player() -> Setup {
        Setup {
            game: Some(GAME.into()),
            engine: Some("engine".into()),
            protocol: Some(SpokenProtocol {
                name: "wire".into(),
                version: 4,
            }),
            build: Some("101".into()),
            components: BTreeMap::from([("client".into(), Version(1, 10, 0))]),
            capabilities: BTreeSet::from(["voice/1".into(), "more".into()]),
            adapters: vec![InstalledAdapter {
                id: "adapter".into(),
                api: 1,
                version: Version(1, 0, 3),
                publisher: "ab".repeat(32),
            }],
        }
    }

    #[test]
    fn a_game_that_fits_in_every_field_is_compatible() {
        let findings = compare(GAME, &server(), &player());
        assert_eq!(findings, Findings::default());
        assert_eq!(findings.verdict(), Verdict::Compatible);
    }

    /// Test R9-1 of the architecture plan.
    #[test]
    fn each_field_alone_makes_a_game_incompatible() {
        let changes: [Change<Setup>; 13] = [
            |player| player.game = Some("org.example.Game".into()),
            |player| player.engine = Some("other".into()),
            |player| player.protocol.as_mut().unwrap().name = "other".into(),
            |player| player.protocol.as_mut().unwrap().version = 2,
            |player| player.protocol.as_mut().unwrap().version = 6,
            |player| player.build = Some("102".into()),
            |player| player.components.clear(),
            |player| player.components = [("client".into(), Version(1, 1, 9))].into(),
            |player| player.components = [("client".into(), Version(2, 0, 1))].into(),
            |player| player.capabilities.clear(),
            |player| player.adapters[0].api = 2,
            |player| player.adapters[0].version = Version(0, 9, 9),
            |player| player.adapters[0].publisher = "cd".repeat(32),
        ];
        for (number, change) in changes.into_iter().enumerate() {
            let mut player = player();
            change(&mut player);
            let findings = compare(GAME, &server(), &player);
            assert_eq!(findings.verdict(), Verdict::Incompatible, "{number}");
            assert_eq!(findings.incompatible.len(), 1, "{number}");
        }
    }

    /// Tests R9-2 and R9-4 of the architecture plan.
    #[test]
    fn each_missing_field_makes_the_result_unknown() {
        let by_player: [(&str, Change<Setup>); 5] = [
            ("game", |player| player.game = None),
            ("engine", |player| player.engine = None),
            ("protocol", |player| player.protocol = None),
            ("builds", |player| player.build = None),
            ("adapter", |player| player.adapters.clear()),
        ];
        for (field, change) in by_player {
            let mut player = player();
            change(&mut player);
            let findings = compare(GAME, &server(), &player);
            assert_eq!(findings.verdict(), Verdict::Unknown, "{field}");
            assert_eq!(findings.unknown, [field]);
        }
        let by_server: [(&str, Change<Descriptor>); 5] = [
            ("engine", |server| server.engine = None),
            ("protocol", |server| server.protocol = None),
            ("builds", |server| server.builds.clear()),
            ("component", |server| server.component = None),
            ("adapter", |server| server.adapter = None),
        ];
        for (field, change) in by_server {
            let mut server = server();
            change(&mut server);
            let findings = compare(GAME, &server, &player());
            assert_eq!(findings.verdict(), Verdict::Unknown, "{field}");
            assert_eq!(findings.unknown, [field]);
        }
        let only_game = compare(GAME, &Descriptor::default(), &player());
        assert_eq!(only_game.verdict(), Verdict::Unknown);
    }

    #[test]
    fn a_descriptor_survives_the_encoding() {
        for descriptor in [server(), Descriptor::default()] {
            let bytes = cbor::encode(&descriptor.to_value());
            let value = cbor::decode(&bytes).unwrap();
            assert_eq!(Descriptor::from_value(&value), descriptor);
        }
    }

    #[test]
    fn what_cannot_be_read_does_not_become_compatible() {
        let Value::Map(fields) = server().to_value() else {
            unreachable!();
        };
        for index in 0..fields.len() {
            let mut fields = fields.clone();
            fields[index].1 = Value::Array(vec![Value::Uint(1)]);
            let descriptor = Descriptor::from_value(&Value::Map(fields));
            let verdict = compare(GAME, &descriptor, &player()).verdict();
            assert_ne!(verdict, Verdict::Compatible, "{index}");
        }
        assert_eq!(Descriptor::from_value(&Value::Null), Descriptor::default());
    }

    #[test]
    fn a_descriptor_has_limits() {
        assert_eq!(server().check(), Ok(()));
        let changes: [Change<Descriptor>; 5] = [
            |server| server.engine = Some("e".repeat(65)),
            |server| server.engine = Some(String::new()),
            |server| server.builds = vec!["1".into(); 17],
            |server| server.protocol.as_mut().unwrap().min = 6,
            |server| server.adapter.as_mut().unwrap().publisher = "key".into(),
        ];
        for change in changes {
            let mut server = server();
            change(&mut server);
            assert!(server.check().is_err());
        }
    }
}
