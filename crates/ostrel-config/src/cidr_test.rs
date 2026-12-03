use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::*;

fn cidr(text: &str) -> Cidr {
    text.parse().unwrap()
}

fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

#[test]
fn parses_ipv4_and_ipv6_networks_and_displays_them_as_written() {
    for text in [
        "10.0.0.0/8",
        "192.168.1.7/32",
        "0.0.0.0/0",
        "fd00::/8",
        "::1/128",
    ] {
        assert_eq!(cidr(text).to_string(), text);
    }
}

#[test]
fn rejects_an_address_without_a_prefix_length() {
    assert_eq!(
        "10.0.0.0".parse::<Cidr>(),
        Err(CidrError::MissingPrefixLength {
            input: "10.0.0.0".to_owned()
        })
    );
}

#[test]
fn rejects_what_is_not_an_ip_address() {
    for input in [
        "proxy.internal/8",
        "/8",
        "10.0.0/8",
        " 10.0.0.0/8",
        "[::1]/128",
    ] {
        assert_eq!(
            input.parse::<Cidr>(),
            Err(CidrError::InvalidAddress {
                input: input.to_owned()
            }),
            "{input:?}"
        );
    }
}

#[test]
fn rejects_a_prefix_length_that_is_not_a_number() {
    for input in [
        "10.0.0.0/",
        "10.0.0.0/-1",
        "10.0.0.0/+8",
        "10.0.0.0/8 ",
        "10.0.0.0/x",
        "10.0.0.0/256",
    ] {
        assert_eq!(
            input.parse::<Cidr>(),
            Err(CidrError::InvalidPrefixLength {
                input: input.to_owned()
            }),
            "{input:?}"
        );
    }
}

#[test]
fn rejects_a_prefix_longer_than_the_address() {
    assert_eq!(
        "10.0.0.0/33".parse::<Cidr>(),
        Err(CidrError::PrefixLengthTooLong {
            input: "10.0.0.0/33".to_owned(),
            max: 32
        })
    );
    assert_eq!(
        "fd00::/129".parse::<Cidr>(),
        Err(CidrError::PrefixLengthTooLong {
            input: "fd00::/129".to_owned(),
            max: 128
        })
    );
}

#[test]
fn errors_describe_the_expected_notation() {
    assert_eq!(
        CidrError::MissingPrefixLength {
            input: "10.0.0.0".to_owned()
        }
        .to_string(),
        "`10.0.0.0` has no prefix length; expected an IP network such as 10.0.0.0/8"
    );
    assert_eq!(
        CidrError::InvalidAddress {
            input: "x/8".to_owned()
        }
        .to_string(),
        "`x/8` does not start with an IP address; expected an IP network such as 10.0.0.0/8"
    );
    assert_eq!(
        CidrError::InvalidPrefixLength {
            input: "10.0.0.0/x".to_owned()
        }
        .to_string(),
        "`10.0.0.0/x` has an invalid prefix length; expected an IP network such as 10.0.0.0/8"
    );
    assert_eq!(
        CidrError::PrefixLengthTooLong {
            input: "10.0.0.0/33".to_owned(),
            max: 32
        }
        .to_string(),
        "`10.0.0.0/33` has a prefix length above 32"
    );
}

#[test]
fn an_ipv4_network_contains_the_addresses_sharing_its_prefix() {
    let network = cidr("10.1.0.0/16");
    assert!(network.contains(v4(10, 1, 0, 0)));
    assert!(network.contains(v4(10, 1, 255, 255)));
    assert!(!network.contains(v4(10, 2, 0, 0)));
    assert!(!network.contains(v4(11, 1, 0, 0)));
}

#[test]
fn host_bits_of_the_written_address_are_ignored() {
    let network = cidr("10.1.2.3/16");
    assert!(network.contains(v4(10, 1, 200, 9)));
    assert!(!network.contains(v4(10, 2, 2, 3)));
}

#[test]
fn a_full_length_prefix_contains_exactly_its_address() {
    assert!(cidr("192.168.1.7/32").contains(v4(192, 168, 1, 7)));
    assert!(!cidr("192.168.1.7/32").contains(v4(192, 168, 1, 8)));
    assert!(cidr("::1/128").contains(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    assert!(!cidr("::1/128").contains(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
}

#[test]
fn a_zero_length_prefix_contains_every_address_of_its_family() {
    assert!(cidr("0.0.0.0/0").contains(v4(255, 255, 255, 255)));
    assert!(!cidr("0.0.0.0/0").contains(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    assert!(cidr("::/0").contains(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    assert!(!cidr("::/0").contains(v4(10, 0, 0, 1)));
}

#[test]
fn an_ipv6_network_contains_the_addresses_sharing_its_prefix() {
    let network = cidr("fd00:1::/32");
    assert!(network.contains(IpAddr::V6(Ipv6Addr::new(0xfd00, 1, 0xffff, 0, 0, 0, 0, 1))));
    assert!(!network.contains(IpAddr::V6(Ipv6Addr::new(0xfd00, 2, 0, 0, 0, 0, 0, 1))));
}

#[test]
fn an_ipv4_mapped_ipv6_address_is_matched_as_its_ipv4_address() {
    let mapped = IpAddr::V6(Ipv4Addr::new(127, 0, 0, 1).to_ipv6_mapped());
    assert!(cidr("127.0.0.0/8").contains(mapped));
    assert!(!cidr("::ffff:0:0/96").contains(mapped));
}

#[test]
fn deserializes_from_its_text_and_refuses_malformed_text() {
    assert_eq!(
        crate::yaml::from_yaml_str::<Cidr>("10.0.0.0/8"),
        Ok(cidr("10.0.0.0/8"))
    );
    assert_eq!(
        crate::yaml::from_yaml_str::<Cidr>("10.0.0.0")
            .unwrap_err()
            .message(),
        "`10.0.0.0` has no prefix length; expected an IP network such as 10.0.0.0/8"
    );
}
