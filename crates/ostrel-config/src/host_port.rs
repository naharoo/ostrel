use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::str::FromStr;

use serde::de::{self, Deserialize, Deserializer};

/// A `host:port` network address as written in config (`0.0.0.0:7700`, `[::1]:9090`, `redis-0:26379`).
/// The host is kept as written; resolving it is the caller's business.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostPort {
    host: String,
    port: u16,
}

impl HostPort {
    pub fn all_interfaces(port: u16) -> Self {
        Self {
            host: "0.0.0.0".to_owned(),
            port,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The same host on another port.
    #[must_use]
    pub fn on_port(&self, port: u16) -> Self {
        Self {
            host: self.host.clone(),
            port,
        }
    }

    /// Whether the address reaches this machine only: `localhost` or a loopback IP literal. Any other host
    /// name is not resolved, so it is not loopback, and neither is an IPv4-mapped IPv6 address.
    pub fn is_loopback(&self) -> bool {
        if self.host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        let literal = self
            .host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .map_or_else(
                || self.host.parse::<IpAddr>().ok(),
                |host| host.parse::<Ipv6Addr>().ok().map(IpAddr::V6),
            );
        literal.is_some_and(|address| address.is_loopback())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostPortError {
    #[error("`{input}` has no port; expected host:port")]
    MissingPort { input: String },
    #[error("`{input}` has no host; expected host:port")]
    MissingHost { input: String },
    #[error("`{input}` has an invalid port; expected a number from 0 to 65535")]
    InvalidPort { input: String },
    #[error("`{input}` has an IPv6 host without brackets; write [address]:port")]
    UnbracketedIpv6Host { input: String },
    #[error("`{input}` has whitespace in its host")]
    WhitespaceInHost { input: String },
}

impl FromStr for HostPort {
    type Err = HostPortError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let owned_input = || input.to_owned();
        let (host, port) = input
            .rsplit_once(':')
            .ok_or_else(|| HostPortError::MissingPort {
                input: owned_input(),
            })?;
        if host.is_empty() {
            return Err(HostPortError::MissingHost {
                input: owned_input(),
            });
        }
        if host.chars().any(char::is_whitespace) {
            return Err(HostPortError::WhitespaceInHost {
                input: owned_input(),
            });
        }
        let bracketed = host.starts_with('[') && host.ends_with(']');
        if host.contains(':') && !bracketed {
            return Err(HostPortError::UnbracketedIpv6Host {
                input: owned_input(),
            });
        }
        if !port.bytes().all(|byte| byte.is_ascii_digit())
            || (port.len() > 1 && port.starts_with('0'))
        {
            return Err(HostPortError::InvalidPort {
                input: owned_input(),
            });
        }
        let port = port
            .parse()
            .ok()
            .ok_or_else(|| HostPortError::InvalidPort {
                input: owned_input(),
            })?;
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }
}

impl fmt::Display for HostPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

impl<'de> Deserialize<'de> for HostPort {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = String::deserialize(deserializer)?;
        input.parse().map_err(de::Error::custom)
    }
}

impl serde::Serialize for HostPort {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(test)]
#[path = "host_port_test.rs"]
mod host_port_test;
