use ostrel_config::{
    HostPort, HttpListenerConfig, KeepaliveConfig, ListenerConfig, ListenerKind, ListenerTls,
};

use super::*;

fn listener(name: &str, kind: ListenerKind) -> ListenerConfig {
    ListenerConfig {
        name: name.to_owned(),
        kind,
        bind: HostPort::all_interfaces(7700),
        tls: None,
        expose: vec!["internal".to_owned()],
        require_client_auth: true,
        accept_user_auth: true,
        serve_oauth: None,
        max_connections: 10_000,
        max_concurrent_streams_per_connection: 1_000,
        keepalive: KeepaliveConfig::default(),
        trusted_proxies: Vec::new(),
        http: None,
    }
}

#[test]
fn a_grpc_listener_is_one_this_release_serves() {
    let listeners = [listener("internal", ListenerKind::Grpc)];

    assert_eq!(servable(&listeners), Ok(vec![&listeners[0]]));
}

#[test]
fn an_http_listener_is_refused_because_this_release_has_no_http_edge() {
    let mut http = listener("public", ListenerKind::Http);
    http.http = Some(HttpListenerConfig::default());
    let listeners = [http];

    assert_eq!(
        servable(&listeners),
        Err(vec![ListenerUnsupported::HttpEdge {
            name: "public".to_owned()
        }])
    );
    assert_eq!(
        ListenerUnsupported::HttpEdge {
            name: "public".to_owned()
        }
        .to_string(),
        "listener `public`: an http listener needs the HTTP+SSE edge, which this release does not serve"
    );
}

#[test]
fn a_listener_that_would_terminate_tls_itself_is_refused() {
    let mut tls = listener("internal", ListenerKind::Grpc);
    tls.tls = Some(ListenerTls {
        cert_file: "/etc/ostrel/tls.pem".into(),
        key_file: "/run/secrets/tls.key".into(),
    });
    let listeners = [tls];

    assert_eq!(
        servable(&listeners),
        Err(vec![ListenerUnsupported::Tls {
            name: "internal".to_owned()
        }])
    );
    assert_eq!(
        ListenerUnsupported::Tls {
            name: "internal".to_owned()
        }
        .to_string(),
        "listener `internal`: `tls` needs a terminator this release does not have; put one in front of it"
    );
}

#[test]
fn every_listener_this_release_cannot_serve_is_named_at_once() {
    let mut tls = listener("internal", ListenerKind::Grpc);
    tls.tls = Some(ListenerTls {
        cert_file: "/etc/ostrel/tls.pem".into(),
        key_file: "/run/secrets/tls.key".into(),
    });
    let listeners = [tls, listener("public", ListenerKind::Http)];

    assert_eq!(
        servable(&listeners),
        Err(vec![
            ListenerUnsupported::Tls {
                name: "internal".to_owned()
            },
            ListenerUnsupported::HttpEdge {
                name: "public".to_owned()
            },
        ])
    );
}
