use super::*;

#[test]
fn parses_ipv4_host_and_port() {
    let address: HostPort = "0.0.0.0:7700".parse().unwrap();
    assert_eq!((address.host(), address.port()), ("0.0.0.0", 7700));
}

#[test]
fn parses_dns_host() {
    let address: HostPort = "redis-sentinel-0:26379".parse().unwrap();
    assert_eq!(
        (address.host(), address.port()),
        ("redis-sentinel-0", 26379)
    );
}

#[test]
fn parses_bracketed_ipv6_host() {
    let address: HostPort = "[::1]:9090".parse().unwrap();
    assert_eq!((address.host(), address.port()), ("[::1]", 9090));
}

#[test]
fn accepts_port_zero_and_the_highest_port() {
    assert_eq!("localhost:0".parse::<HostPort>().map(|a| a.port()), Ok(0));
    assert_eq!(
        "localhost:65535".parse::<HostPort>().map(|a| a.port()),
        Ok(65535)
    );
}

#[test]
fn displays_as_host_colon_port() {
    let address: HostPort = "[::]:7790".parse().unwrap();
    assert_eq!(address.to_string(), "[::]:7790");
}

#[test]
fn all_interfaces_binds_ipv4_unspecified_address() {
    assert_eq!(HostPort::all_interfaces(9090).to_string(), "0.0.0.0:9090");
}

#[test]
fn rejects_missing_port() {
    assert_eq!(
        "localhost".parse::<HostPort>(),
        Err(HostPortError::MissingPort {
            input: "localhost".to_owned()
        })
    );
}

#[test]
fn rejects_empty_port() {
    assert_eq!(
        "localhost:".parse::<HostPort>(),
        Err(HostPortError::InvalidPort {
            input: "localhost:".to_owned()
        })
    );
}

#[test]
fn rejects_missing_host() {
    assert_eq!(
        ":7700".parse::<HostPort>(),
        Err(HostPortError::MissingHost {
            input: ":7700".to_owned()
        })
    );
}

#[test]
fn rejects_port_above_65535() {
    assert_eq!(
        "localhost:65536".parse::<HostPort>(),
        Err(HostPortError::InvalidPort {
            input: "localhost:65536".to_owned()
        })
    );
}

#[test]
fn rejects_non_numeric_port() {
    assert_eq!(
        "localhost:http".parse::<HostPort>(),
        Err(HostPortError::InvalidPort {
            input: "localhost:http".to_owned()
        })
    );
}

#[test]
fn rejects_a_port_with_leading_zeros() {
    for input in ["localhost:0080", "localhost:00", "localhost:007700"] {
        assert_eq!(
            input.parse::<HostPort>(),
            Err(HostPortError::InvalidPort {
                input: input.to_owned()
            }),
            "{input}"
        );
    }
}

#[test]
fn rejects_signed_port() {
    assert_eq!(
        "localhost:+80".parse::<HostPort>(),
        Err(HostPortError::InvalidPort {
            input: "localhost:+80".to_owned()
        })
    );
}

#[test]
fn rejects_unbracketed_ipv6_host() {
    assert_eq!(
        "::1:80".parse::<HostPort>(),
        Err(HostPortError::UnbracketedIpv6Host {
            input: "::1:80".to_owned()
        })
    );
}

#[test]
fn rejects_whitespace_in_host() {
    assert_eq!(
        "local host:80".parse::<HostPort>(),
        Err(HostPortError::WhitespaceInHost {
            input: "local host:80".to_owned()
        })
    );
}

#[test]
fn deserialization_reports_invalid_address() {
    let error = crate::yaml::from_yaml_str::<HostPort>("localhost").unwrap_err();
    assert_eq!(
        error.message(),
        "`localhost` has no port; expected host:port"
    );
}

#[test]
fn loopback_addresses_are_loopback() {
    for address in [
        "127.0.0.1:7700",
        "127.255.255.254:7700",
        "localhost:7700",
        "LocalHost:7700",
        "[::1]:7700",
    ] {
        let parsed: HostPort = address.parse().unwrap();
        assert!(parsed.is_loopback(), "{address} is a loopback address");
    }
}

#[test]
fn every_other_host_is_not_loopback() {
    for address in [
        "0.0.0.0:7700",
        "[::]:7700",
        "10.0.0.5:7700",
        "128.0.0.1:7700",
        "[::ffff:127.0.0.1]:7700",
        "[2001:db8::1]:7700",
        "example.com:7700",
        "localhost.example.com:7700",
        "redis-0:7700",
    ] {
        let parsed: HostPort = address.parse().unwrap();
        assert!(!parsed.is_loopback(), "{address} is not a loopback address");
    }
}

#[test]
fn on_port_keeps_the_host_and_replaces_the_port() {
    for (input, port, expected) in [
        ("127.0.0.1:7700", 0, "127.0.0.1:0"),
        ("localhost:9090", 4000, "localhost:4000"),
        ("[::1]:7700", 65535, "[::1]:65535"),
    ] {
        let moved = input.parse::<HostPort>().unwrap().on_port(port);

        assert_eq!(moved.to_string(), expected);
    }
}
