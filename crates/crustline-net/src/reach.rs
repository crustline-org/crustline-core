//! What a Hub tells a server about its public addresses.
//!
//! Provisional, like the other messages of a Hub. The answer is the word of
//! one Hub, so the node compares several and shows only what it announced
//! itself.

use std::net::IpAddr;

use crustline_core::cbor::Value;

/// Where a Hub takes the request: the array of one ServerID.
pub const PATH: &str = "reach";

/// How an attempt to connect to an announced address has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The server has proven there that it has its key.
    Reachable,
    /// Nothing answers, which is what most firewalls look like.
    Timeout,
    /// The machine answers that nothing listens at this port.
    Refused,
    /// Something answers that is not a Crustline node.
    OtherProgram,
    /// A Crustline node answers that cannot prove to be this server.
    OtherServer,
    /// One of the failures above. A Hub does not say which one if the request
    /// came from another address, because it could be used to scan strangers.
    Unreachable,
    /// The Hub cannot or must not try this address.
    NotChecked,
    /// The Hub has tried this address or its neighbours too often.
    RateLimited,
}

impl Outcome {
    const ALL: [Self; 8] = [
        Self::Reachable,
        Self::Timeout,
        Self::Refused,
        Self::OtherProgram,
        Self::OtherServer,
        Self::Unreachable,
        Self::NotChecked,
        Self::RateLimited,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reachable => "reachable",
            Self::Timeout => "timeout",
            Self::Refused => "refused",
            Self::OtherProgram => "other_program",
            Self::OtherServer => "other_server",
            Self::Unreachable => "unreachable",
            Self::NotChecked => "not_checked",
            Self::RateLimited => "rate_limited",
        }
    }

    /// Whether the outcome says something about the server and not only about
    /// the Hub.
    pub fn is_conclusive(self) -> bool {
        !matches!(self, Self::NotChecked | Self::RateLimited)
    }
}

/// One announced address and what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub host: String,
    pub port: u16,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// Where the request came from, if the Hub knows it.
    pub observed: Option<IpAddr>,
    /// `None` while the Hub is still trying or has no time. Ask again later.
    pub checked: Option<Vec<Checked>>,
}

impl Report {
    pub fn to_value(&self) -> Value {
        let observed = self.observed.map(|ip| Value::Text(ip.to_string()));
        let checked = self.checked.as_ref().map(|checked| {
            let checked = checked.iter().map(|address| {
                Value::Array(vec![
                    Value::text(&address.host),
                    Value::Uint(address.port.into()),
                    Value::text(address.outcome.as_str()),
                ])
            });
            Value::Array(checked.collect())
        });
        fields(
            observed.unwrap_or(Value::Null),
            checked.unwrap_or(Value::Null),
        )
    }

    /// `None` if the answer is malformed. Later versions may add fields and
    /// outcomes.
    pub fn from_value(value: Value) -> Option<Self> {
        let Value::Map(fields) = value else {
            return None;
        };
        let mut fields = fields.into_iter();
        let (Some((Value::Uint(0), observed)), Some((Value::Uint(1), checked))) =
            (fields.next(), fields.next())
        else {
            return None;
        };
        Some(Self {
            observed: match observed {
                Value::Null => None,
                Value::Text(ip) => Some(ip.parse().ok()?),
                _ => return None,
            },
            checked: match checked {
                Value::Null => None,
                Value::Array(items) => {
                    Some(items.into_iter().map(read_checked).collect::<Option<_>>()?)
                }
                _ => return None,
            },
        })
    }
}

fn fields(observed: Value, checked: Value) -> Value {
    Value::Map(vec![(Value::Uint(0), observed), (Value::Uint(1), checked)])
}

fn read_checked(value: Value) -> Option<Checked> {
    let Value::Array(fields) = value else {
        return None;
    };
    let mut fields = fields.into_iter();
    let (Value::Text(host), Value::Uint(port), Value::Text(outcome)) =
        (fields.next()?, fields.next()?, fields.next()?)
    else {
        return None;
    };
    let mut known = Outcome::ALL.into_iter();
    let outcome = known.find(|known| known.as_str() == outcome);
    Some(Checked {
        host,
        port: port.try_into().ok()?,
        outcome: outcome.unwrap_or(Outcome::NotChecked),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_survives_the_way() {
        let checked = Outcome::ALL.map(|outcome| Checked {
            host: "play.example.org".into(),
            port: 7443,
            outcome,
        });
        for report in [
            Report {
                observed: Some("2001:db8::1".parse().unwrap()),
                checked: Some(checked.into()),
            },
            Report {
                observed: None,
                checked: None,
            },
        ] {
            assert_eq!(Report::from_value(report.to_value()), Some(report));
        }
    }

    #[test]
    fn an_outcome_of_a_later_version_says_nothing() {
        let address = vec![Value::text("a"), Value::Uint(1), Value::text("new")];
        let checked = Value::Array(vec![Value::Array(address)]);
        let report = Report::from_value(fields(Value::Null, checked));
        let checked = report.unwrap().checked.unwrap();
        assert_eq!(checked[0].outcome, Outcome::NotChecked);
    }

    #[test]
    fn other_forms_are_refused() {
        for (observed, checked) in [
            (Value::text("nowhere"), Value::Null),
            (Value::Uint(1), Value::Null),
            (Value::Null, Value::Uint(1)),
            (Value::Null, Value::Array(vec![Value::Array(Vec::new())])),
        ] {
            let value = fields(observed, checked);
            assert_eq!(Report::from_value(value), None);
        }
        assert_eq!(Report::from_value(Value::Null), None);
    }
}
