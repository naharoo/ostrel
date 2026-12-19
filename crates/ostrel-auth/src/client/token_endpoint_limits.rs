use std::net::IpAddr;
use std::num::NonZeroU32;
use std::time::SystemTime;

use ostrel_config::{ClientAuthConfig, token_limit_violations};

use super::rate_limit::{RateLimit, RateLimited, RateLimiter, TokenLimitsRefused};

const DEFAULT_REQUESTS_PER_SECOND: NonZeroU32 = NonZeroU32::new(20).unwrap();
const DEFAULT_BURST: NonZeroU32 = NonZeroU32::new(40).unwrap();

/// What a limit of the token endpoint refused, as an observer is told of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Throttled<'a> {
    /// A request over the limit of its source address.
    Source,
    /// A request over the limit of the Client with this id.
    Client(&'a str),
}

/// What a node does with each throttled request of the token endpoint. It runs on the thread of the request, so it
/// must be fast and must not panic.
pub type ThrottleObserver = std::sync::Arc<dyn Fn(Throttled<'_>) + Send + Sync>;

/// The node-local rate limits of the token endpoint, shared by every listener and the control port of a node: one
/// limit per source IP address and one per `client_id`, at the same rate.
pub struct TokenEndpointLimits {
    per_source: RateLimiter<IpAddr>,
    per_client: RateLimiter<String>,
    observer: Option<ThrottleObserver>,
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
            observer: None,
        }
    }

    /// The same limits, telling `observer` of each request they refuse.
    #[must_use]
    pub fn observed_by(self, observer: ThrottleObserver) -> Self {
        Self {
            observer: Some(observer),
            ..self
        }
    }

    /// Admits a request from `source`; an IPv4-mapped IPv6 address counts as its IPv4 address.
    pub fn admit_source(&self, source: IpAddr, now: SystemTime) -> Result<(), RateLimited> {
        self.per_source
            .admit(&source.to_canonical(), now)
            .inspect_err(|_limited| self.told(Throttled::Source))
    }

    /// Admits a refusal sent from `source` to the control port, which spends the same limit of the source as the
    /// token endpoint but has no token endpoint to throttle: what it refuses is never told to the observer.
    pub fn admit_control_source(&self, source: IpAddr, now: SystemTime) -> Result<(), RateLimited> {
        self.per_source.admit(&source.to_canonical(), now)
    }

    pub(crate) fn admit_client(&self, client_id: &str, now: SystemTime) -> Result<(), RateLimited> {
        self.per_client
            .admit(client_id, now)
            .inspect_err(|_limited| self.told(Throttled::Client(client_id)))
    }

    fn told(&self, throttled: Throttled<'_>) {
        if let Some(observer) = &self.observer {
            observer(throttled);
        }
    }
}

impl std::fmt::Debug for TokenEndpointLimits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenEndpointLimits")
            .field("per_source", &self.per_source)
            .field("per_client", &self.per_client)
            .field("observed", &self.observer.is_some())
            .finish()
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
