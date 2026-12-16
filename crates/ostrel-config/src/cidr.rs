use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use serde::de::{self, Deserialize, Deserializer};

const IPV4_BITS: u8 = 32;
const IPV6_BITS: u8 = 128;

/// An IP network in CIDR notation (`10.0.0.0/8`, `fd00::/8`). Host bits of the written address are ignored when
/// matching, and kept for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cidr {
    address: IpAddr,
    prefix_length: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CidrError {
    #[error("`{input}` has no prefix length; expected an IP network such as 10.0.0.0/8")]
    MissingPrefixLength { input: String },
    #[error(
        "`{input}` does not start with an IP address; expected an IP network such as 10.0.0.0/8"
    )]
    InvalidAddress { input: String },
    #[error("`{input}` has an invalid prefix length; expected an IP network such as 10.0.0.0/8")]
    InvalidPrefixLength { input: String },
    #[error("`{input}` has a prefix length above {max}")]
    PrefixLengthTooLong { input: String, max: u8 },
}

impl Cidr {
    /// Whether `address` is in this network. An IPv4-mapped IPv6 address is matched as its IPv4 address.
    pub fn contains(&self, address: IpAddr) -> bool {
        match (self.address, address.to_canonical()) {
            (IpAddr::V4(network), IpAddr::V4(candidate)) => self.shares_prefix(
                u128::from(network.to_bits() ^ candidate.to_bits()),
                IPV4_BITS,
            ),
            (IpAddr::V6(network), IpAddr::V6(candidate)) => {
                self.shares_prefix(network.to_bits() ^ candidate.to_bits(), IPV6_BITS)
            }
            (IpAddr::V4(_), IpAddr::V6(_)) | (IpAddr::V6(_), IpAddr::V4(_)) => false,
        }
    }

    /// `differing` holds the bits in which two addresses of `width` bits differ.
    fn shares_prefix(&self, differing: u128, width: u8) -> bool {
        let host_bits = u32::from(width.saturating_sub(self.prefix_length));
        differing.checked_shr(host_bits).unwrap_or(0) == 0
    }
}

impl FromStr for Cidr {
    type Err = CidrError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let owned_input = || input.to_owned();
        let (address, prefix_length) =
            input
                .split_once('/')
                .ok_or_else(|| CidrError::MissingPrefixLength {
                    input: owned_input(),
                })?;
        let address: IpAddr =
            address
                .parse()
                .map_err(|_not_an_address| CidrError::InvalidAddress {
                    input: owned_input(),
                })?;
        let invalid_prefix_length = || CidrError::InvalidPrefixLength {
            input: owned_input(),
        };
        if prefix_length.is_empty() || !prefix_length.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid_prefix_length());
        }
        let prefix_length: u8 = prefix_length
            .parse()
            .map_err(|_out_of_range| invalid_prefix_length())?;
        let max = match address {
            IpAddr::V4(_) => IPV4_BITS,
            IpAddr::V6(_) => IPV6_BITS,
        };
        if prefix_length > max {
            return Err(CidrError::PrefixLengthTooLong {
                input: owned_input(),
                max,
            });
        }
        Ok(Self {
            address,
            prefix_length,
        })
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.address, self.prefix_length)
    }
}

impl<'de> Deserialize<'de> for Cidr {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = String::deserialize(deserializer)?;
        input.parse().map_err(de::Error::custom)
    }
}

impl serde::Serialize for Cidr {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(test)]
#[path = "cidr_test.rs"]
mod cidr_test;
