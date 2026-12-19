use super::is_reserved;

#[test]
fn every_reserved_name_is_reserved() {
    for name in ["authorization", "traceparent", "tracestate", "baggage"] {
        assert!(is_reserved(name), "{name}");
    }
}

#[test]
fn every_key_under_a_reserved_prefix_is_reserved() {
    for key in ["ostrel-", "ostrel-sdk", "grpc-", "grpc-timeout"] {
        assert!(is_reserved(key), "{key}");
    }
}

#[test]
fn a_key_that_only_looks_like_a_reserved_one_is_not() {
    for key in [
        "x-ostrel-meta-region",
        "ostrel",
        "grpc",
        "authorization-extra",
        "traceparents",
        "x-baggage",
    ] {
        assert!(!is_reserved(key), "{key}");
    }
}
