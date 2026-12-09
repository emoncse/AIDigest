use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::UnknownVariant;

/// How a channel's system prompt is combined with whatever the client sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InjectionMode {
    /// Channel prompt first, then the client's own system prompt.
    #[default]
    Prepend,
    /// Channel prompt only; every client system prompt is discarded.
    Override,
    /// Client's system prompt first, then the channel prompt.
    Append,
}

impl InjectionMode {
    pub const ALL: [Self; 3] = [Self::Prepend, Self::Override, Self::Append];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prepend => "prepend",
            Self::Override => "override",
            Self::Append => "append",
        }
    }
}

impl fmt::Display for InjectionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for InjectionMode {
    type Err = UnknownVariant;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.as_str() == value)
            .ok_or_else(|| UnknownVariant { what: "injection mode", value: value.to_owned() })
    }
}

/// How a channel chooses among its routes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingMode {
    /// Strict priority order; later routes are only reached by failover.
    #[default]
    Sequential,
    /// Rotate the starting route on every request.
    RoundRobin,
    /// Split traffic by percentage.
    Weighted,
}

impl RoutingMode {
    pub const ALL: [Self; 3] = [Self::Sequential, Self::RoundRobin, Self::Weighted];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sequential => "sequential",
            Self::RoundRobin => "round_robin",
            Self::Weighted => "weighted",
        }
    }
}

impl fmt::Display for RoutingMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RoutingMode {
    type Err = UnknownVariant;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.as_str() == value)
            .ok_or_else(|| UnknownVariant { what: "routing mode", value: value.to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_forms_agree_across_serde_and_parse() {
        for mode in InjectionMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, format!("\"{}\"", mode.as_str()));
            assert_eq!(mode.as_str().parse::<InjectionMode>().unwrap(), mode);
        }
        for mode in RoutingMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, format!("\"{}\"", mode.as_str()));
            assert_eq!(mode.as_str().parse::<RoutingMode>().unwrap(), mode);
        }
        assert!("random".parse::<RoutingMode>().is_err());
        assert!("replace".parse::<InjectionMode>().is_err());
    }
}
