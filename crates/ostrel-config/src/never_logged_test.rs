use super::*;

#[test]
fn a_name_that_ends_in_a_secret_word_is_never_logged() {
    for name in [
        "payload",
        "token",
        "secret",
        "password",
        "authorization",
        "bearer",
        "credentials",
        "api_key",
        "private_key",
        "client_secret",
        "bearer_token",
        "db_password",
        "request_payload",
    ] {
        assert!(is_never_logged(name), "{name}");
    }
}

#[test]
fn a_name_that_only_looks_like_a_secret_word_is_logged() {
    for name in [
        "idempotency_key",
        "tokens_issued",
        "secretary",
        "payload_bytes",
        "monkey",
        "",
        "xpayload",
    ] {
        assert!(!is_never_logged(name), "{name}");
    }
}
