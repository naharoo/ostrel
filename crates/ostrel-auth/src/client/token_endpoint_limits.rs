use std::net::IpAddr;
use std::num::NonZeroU32;
use std::time::SystemTime;

use ostrel_config::ClientAuthConfig;

use super::rate_limit::{RateLimit, RateLimited, RateLimiter};

const DEFAULT_REQUESTS_PER_SECOND: NonZeroU32 = NonZeroU32::new(20).unwrap();
const DEFAULT_BURST: NonZeroU32 = NonZeroU32::new(40).unwrap();

/// The node-local rate limits of the token endpoint, shared by every listener and the control port of a node: one
/// limit per source IP address and one per `client_id`, at the same rate.
#[derive(Debug)]
pub struct TokenEndpointLimits {
    per_source: RateLimiter<IpAddr>,
    per_client: RateLimiter<String>,
}

impl TokenEndpointLimits {
    /// The limits `client` configures.
    ///
    /// A zero rate or burst, which validation refuses, is read as the default rather than as no limit.
    pub fn from_config(client: &ClientAuthConfig) -> Self {
        Self::new(RateLimit::new(
            NonZeroU32::new(client.token_rate_per_second).unwrap_or(DEFAULT_REQUESTS_PER_SECOND),
            NonZeroU32::new(client.token_burst).unwrap_or(DEFAULT_BURST),
        ))
    }

    pub fn new(limit: RateLimit) -> Self {
        Self {
            per_source: RateLimiter::new(limit),
            per_client: RateLimiter::new(limit),
        }
    }

    /// Admits a request from `source`; an IPv4-mapped IPv6 address counts as its IPv4 address.
    pub fn admit_source(&self, source: IpAddr, now: SystemTime) -> Result<(), RateLimited> {
        self.per_source.admit(&source.to_canonical(), now)
    }

    pub(crate) fn admit_client(&self, client_id: &str, now: SystemTime) -> Result<(), RateLimited> {
        self.per_client.admit(client_id, now)
    }
}

impl Default for TokenEndpointLimits {
    fn default() -> Self {
        Self::new(RateLimit::new(DEFAULT_REQUESTS_PER_SECOND, DEFAULT_BURST))
    }
}

#[cfg(test)]
#[path = "token_endpoint_limits_test.rs"]
mod token_endpoint_limits_test;
