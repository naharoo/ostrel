use std::net::IpAddr;

use axum::http::{HeaderMap, HeaderValue};

use super::*;

fn headers(values: &[&[u8]]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(X_FORWARDED_FOR, HeaderValue::from_bytes(value).unwrap());
    }
    headers
}

fn ips(texts: &[&str]) -> Vec<IpAddr> {
    texts.iter().map(|text| text.parse().unwrap()).collect()
}

#[test]
fn no_header_forwards_for_nobody() {
    assert_eq!(forwarded_for(&HeaderMap::new()), Ok(Vec::new()));
}

#[test]
fn the_hops_are_read_left_to_right() {
    assert_eq!(
        forwarded_for(&headers(&[b"203.0.113.9, 10.0.0.7,10.1.2.3"])),
        Ok(ips(&["203.0.113.9", "10.0.0.7", "10.1.2.3"]))
    );
}

#[test]
fn several_header_lines_form_one_list_in_order() {
    assert_eq!(
        forwarded_for(&headers(&[b"203.0.113.9", b"10.0.0.7, 10.1.2.3"])),
        Ok(ips(&["203.0.113.9", "10.0.0.7", "10.1.2.3"]))
    );
}

#[test]
fn ipv6_hops_are_read() {
    assert_eq!(
        forwarded_for(&headers(&[b"2001:db8::7,\tfd00::1"])),
        Ok(ips(&["2001:db8::7", "fd00::1"]))
    );
}

#[test]
fn a_hop_that_is_not_an_ip_address_makes_the_header_malformed() {
    for value in [
        &b"unknown"[..],
        b"10.0.0.7:4711",
        b"[2001:db8::7]",
        b"10.0.0.7,,10.1.2.3",
        b"",
        b"10.0.0.7 10.1.2.3",
        b"proxy.internal",
    ] {
        assert_eq!(
            forwarded_for(&headers(&[value])),
            Err(MalformedForwardedFor),
            "{:?}",
            String::from_utf8_lossy(value)
        );
    }
}

#[test]
fn one_malformed_line_makes_the_whole_list_malformed() {
    assert_eq!(
        forwarded_for(&headers(&[b"10.0.0.7", b"nope"])),
        Err(MalformedForwardedFor)
    );
}

#[test]
fn a_header_that_is_not_visible_ascii_is_malformed() {
    assert_eq!(
        forwarded_for(&headers(&[b"10.0.0.7\xff"])),
        Err(MalformedForwardedFor)
    );
}
