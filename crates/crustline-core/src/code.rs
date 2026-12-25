use std::fmt;

/// The reason a record was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    BadFormat,
    TooLarge,
    UnsupportedVersion,
    WrongNetwork,
    BadChain,
    BadSignature,
    Disputed,
    FutureTs,
    Expired,
    Stale,
    Policy,
}

impl Code {
    /// The name used in the protocol.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BadFormat => "bad_format",
            Self::TooLarge => "too_large",
            Self::UnsupportedVersion => "unsupported_version",
            Self::WrongNetwork => "wrong_network",
            Self::BadChain => "bad_chain",
            Self::BadSignature => "bad_signature",
            Self::Disputed => "disputed",
            Self::FutureTs => "future_ts",
            Self::Expired => "expired",
            Self::Stale => "stale",
            Self::Policy => "policy",
        }
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for Code {}
