use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use ostrel_config::Cidr;

use super::*;

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn ips(texts: &[&str]) -> Vec<IpAddr> {
    texts.iter().map(|text| ip(text)).collect()
}

fn trusting(networks: &[&str]) -> TrustedProxies {
    TrustedProxies::new(
        networks
            .iter()
            .map(|network| network.parse::<Cidr>().unwrap())
            .collect(),
    )
}

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

#[test]
fn without_trusted_proxies_the_peer_is_the_client() {
    assert_eq!(
        TrustedProxies::default().client_address(ip("10.0.0.7"), &ips(&["203.0.113.9"])),
        ip("10.0.0.7")
    );
}

#[test]
fn an_untrusted_peer_cannot_name_another_client() {
    assert_eq!(
        trusting(&["127.0.0.1/32"]).client_address(ip("10.0.0.7"), &ips(&["203.0.113.9"])),
        ip("10.0.0.7")
    );
}

#[test]
fn a_trusted_peer_names_the_client_it_forwards_for() {
    assert_eq!(
        trusting(&["127.0.0.1/32"]).client_address(LOOPBACK, &ips(&["10.0.0.7"])),
        ip("10.0.0.7")
    );
}

#[test]
fn a_trusted_peer_without_forwarded_addresses_is_the_client() {
    assert_eq!(
        trusting(&["127.0.0.1/32"]).client_address(LOOPBACK, &[]),
        LOOPBACK
    );
}

#[test]
fn the_right_most_untrusted_hop_is_the_client_and_hops_left_of_it_are_ignored() {
    let trusted = trusting(&["127.0.0.1/32", "10.1.0.0/16"]);
    assert_eq!(
        trusted.client_address(LOOPBACK, &ips(&["198.51.100.1", "10.0.0.7", "10.1.2.3"])),
        ip("10.0.0.7")
    );
}

#[test]
fn when_every_hop_is_trusted_the_left_most_is_the_client() {
    let trusted = trusting(&["127.0.0.1/32", "10.1.0.0/16"]);
    assert_eq!(
        trusted.client_address(LOOPBACK, &ips(&["10.1.0.9", "10.1.2.3"])),
        ip("10.1.0.9")
    );
}

#[test]
fn ipv4_mapped_addresses_are_matched_and_returned_as_ipv4() {
    let mapped_peer = IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped());
    let mapped_hop = IpAddr::V6(Ipv4Addr::new(10, 0, 0, 7).to_ipv6_mapped());
    let trusted = trusting(&["127.0.0.1/32"]);
    assert_eq!(
        trusted.client_address(mapped_peer, &[mapped_hop]),
        ip("10.0.0.7")
    );
    assert_eq!(
        TrustedProxies::default().client_address(mapped_peer, &[]),
        LOOPBACK
    );
}

#[test]
fn ipv6_proxies_and_clients_are_supported() {
    let trusted = trusting(&["fd00::/8"]);
    assert_eq!(
        trusted.client_address(ip("fd00::1"), &ips(&["2001:db8::7"])),
        IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 7))
    );
}
