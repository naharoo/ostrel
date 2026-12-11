use std::net::IpAddr;
use std::num::NonZeroU32;
use std::time::SystemTime;

use ostrel_config::{ClientAuthConfig, token_limit_violations};

use super::rate_limit::{RateLimit, RateLimited, RateLimiter, TokenLimitsRefused};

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
    /// The limits `client` configures, or the rules its rate and burst break: a zero or a value over a ceiling is
    /// refused, never read as the default or as no limit.
    pub fn from_config(client: &ClientAuthConfig) -> Result<Self, TokenLimitsRefused> {
        let refused = || TokenLimitsRefused {
            violations: token_limit_violations(client.token_rate_per_second, client.token_burst),
        };
        let (Some(rate), Some(burst)) = (
            NonZeroU32::new(client.token_rate_per_second),
            NonZeroU32::new(client.token_burst),
        ) else {
            return Err(refused());
        };
        Ok(Self::new(RateLimit::new(rate, burst)?))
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
        Self::new(RateLimit::of(DEFAULT_REQUESTS_PER_SECOND, DEFAULT_BURST))
    }
}

#[cfg(test)]
#[path = "token_endpoint_limits_test.rs"]
mod token_endpoint_limits_test;
