use std::net::SocketAddr;

use ostrel_config::ClusterConfig;

use super::*;

const BASE: &str = "\
cluster:
  name: acme-prod
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
";

fn config(extra: &str) -> ClusterConfig {
    ClusterConfig::from_yaml(&format!("{BASE}{extra}")).expect("the fixture parses")
}

const ISSUERS: &str = "\
auth:
  control:
    issuers:
      - name: corp
        issuer: https://login.acme.example
        audiences: [ostrel-control]
      - name: ci
        issuer: https://ci.acme.example
        audiences: [ostrel-control]
";

fn bound() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], 7790))
}

#[test]
fn a_node_serves_mcp_unless_the_file_turns_it_off() {
    assert!(serves(&config("")));
    assert!(!serves(&config("control:\n  mcp:\n    enabled: false\n")));
}

#[test]
fn writes_are_offered_only_where_the_file_allows_them() {
    assert!(!writes(&config("")));
    assert!(writes(&config(
        "control:\n  mcp:\n    allow_writes: true\n"
    )));
}

#[test]
fn the_resource_is_named_by_the_public_url_without_a_trailing_slash() {
    let config = config("control:\n  public_url: https://ostrel.acme.example/\n");

    assert_eq!(
        resource_base(&config, bound()),
        "https://ostrel.acme.example"
    );
}

#[test]
fn without_a_public_url_the_resource_is_the_address_the_control_port_bound() {
    assert_eq!(resource_base(&config(""), bound()), "http://127.0.0.1:7790");
    assert_eq!(
        resource_base(&config(""), SocketAddr::from(([10, 1, 2, 3], 7790))),
        "http://10.1.2.3:7790"
    );
}

#[test]
fn the_authorization_servers_are_the_issuers_of_the_control_tokens() {
    assert_eq!(
        authorization_servers(&config(ISSUERS)),
        ["https://login.acme.example", "https://ci.acme.example"]
    );
    assert_eq!(authorization_servers(&config("")), Vec::<String>::new());
}

#[test]
fn the_hosts_answered_to_are_the_public_host_and_the_loopback_of_the_bound_port() {
    let config = config("control:\n  public_url: https://ostrel.acme.example:8443/base\n");

    assert_eq!(
        allowed_hosts(&config, bound()),
        [
            "ostrel.acme.example:8443",
            "127.0.0.1:7790",
            "localhost:7790",
            "[::1]:7790"
        ]
    );
}

#[test]
fn without_a_public_url_any_host_is_answered_to() {
    assert_eq!(allowed_hosts(&config(""), bound()), Vec::<String>::new());
}
