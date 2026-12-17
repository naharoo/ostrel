use std::net::IpAddr;

use ostrel_config::Cidr;

/// The proxies of a listener (`trusted_proxies`) whose forwarded addresses are believed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustedProxies {
    networks: Vec<Cidr>,
}

impl TrustedProxies {
    pub fn new(networks: Vec<Cidr>) -> Self {
        Self { networks }
    }

    /// The address a request counts as coming from. Walking from the peer leftwards through `forwarded_for` (the
    /// `X-Forwarded-For` hops, left-most first), each trusted hop hands over to the hop it forwarded for; the first
    /// untrusted one is the client. Hops left of it may have been written by the client itself and are ignored.
    pub fn client_address(&self, peer: IpAddr, forwarded_for: &[IpAddr]) -> IpAddr {
        let mut client = peer.to_canonical();
        for hop in forwarded_for.iter().rev() {
            if !self.trusts(client) {
                break;
            }
            client = hop.to_canonical();
        }
        client
    }

    /// Whether `address` is one of the trusted proxies.
    pub fn trusts(&self, address: IpAddr) -> bool {
        self.networks
            .iter()
            .any(|network| network.contains(address))
    }
}

#[cfg(test)]
#[path = "trusted_proxies_test.rs"]
mod trusted_proxies_test;
