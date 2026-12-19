//! Where a request to the control port comes from, and the limit on the credentials it presents that are refused.
//!
//! The source is the peer, unless the peer is one of `control.trusted_proxies`: then it is the right-most
//! `X-Forwarded-For` hop that is not a trusted proxy, as on a data listener. The limit is the token endpoint's,
//! one set for every port of the node, charged only when a credential is refused.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request};
use axum::http::HeaderMap;
use axum::http::header::HeaderName;
use ostrel_auth::client::{RateLimited, TokenEndpointLimits, TrustedProxies};

use crate::admin_api::WallClock;

const X_FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

/// Who a request comes from, when the connection says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source(Option<IpAddr>);

impl Source {
    /// A source nobody can name.
    pub const fn unknown() -> Self {
        Self(None)
    }

    /// The address as the audit log writes it.
    pub fn text(self) -> Option<String> {
        self.0.map(|address| address.to_string())
    }
}

/// The trusted proxies of the control port and the limits that refused credentials spend.
#[derive(Clone)]
pub struct ClientSource {
    proxies: Arc<TrustedProxies>,
    limits: Arc<TokenEndpointLimits>,
    /// The clock the limits are decided at, which never steps back.
    at: WallClock,
}

impl ClientSource {
    pub fn new(proxies: TrustedProxies, limits: Arc<TokenEndpointLimits>, at: WallClock) -> Self {
        Self {
            proxies: Arc::new(proxies),
            limits,
            at,
        }
    }

    /// The source of `request`; none where the connection tells nothing.
    pub fn locate(&self, request: &Request) -> Source {
        Source(self.address(request))
    }

    pub(crate) fn address(&self, request: &Request) -> Option<IpAddr> {
        let ConnectInfo(peer) = request.extensions().get::<ConnectInfo<SocketAddr>>()?;
        let peer = peer.ip().to_canonical();
        Some(self.walk(peer, request.headers()).unwrap_or(peer))
    }

    /// From the peer leftwards through the hops, each trusted address hands over to the hop it forwarded for and
    /// the first address that is not trusted is the client; the hops left of it, which the client may have written,
    /// are never read. None where a hop a trusted proxy wrote is not an address, which voids the header.
    fn walk(&self, peer: IpAddr, headers: &HeaderMap) -> Option<IpAddr> {
        let mut hops = Vec::new();
        for line in headers.get_all(X_FORWARDED_FOR) {
            let Ok(text) = line.to_str() else {
                hops.push("");
                continue;
            };
            hops.extend(text.split(','));
        }
        let mut client = peer;
        for hop in hops.into_iter().rev() {
            if !self.proxies.trusts(client) {
                break;
            }
            client = hop
                .trim_matches([' ', '\t'])
                .parse::<IpAddr>()
                .ok()?
                .to_canonical();
        }
        Some(client)
    }

    /// Spends one of the refusals `source` may send. A source nobody can name is never limited.
    pub fn charge(&self, source: Source) -> Result<(), RateLimited> {
        match source.0 {
            Some(address) => self.limits.admit_control_source(address, (self.at)()),
            None => Ok(()),
        }
    }

    /// Spends one of the refusals the source of `request` may send.
    pub fn charge_refusal(&self, request: &Request) -> Result<(), RateLimited> {
        self.charge(self.locate(request))
    }
}

#[cfg(test)]
#[path = "client_source_test.rs"]
mod client_source_test;
