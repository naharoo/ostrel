use super::*;

#[test]
fn the_signing_algorithms_are_the_two_a_gateway_token_is_signed_with() {
    assert_eq!(
        token_signing_algorithm("EdDSA"),
        Ok(TokenSigningAlgorithm::EdDsa)
    );
    assert_eq!(
        token_signing_algorithm("ES256"),
        Ok(TokenSigningAlgorithm::Es256)
    );
}

#[test]
fn an_algorithm_no_gateway_token_is_signed_with_is_refused_by_name() {
    assert_eq!(
        token_signing_algorithm("RS256"),
        Err("a signing key is EdDSA or ES256, not `RS256`".to_owned())
    );
    assert_eq!(
        token_signing_algorithm("eddsa"),
        Err("a signing key is EdDSA or ES256, not `eddsa`".to_owned())
    );
}

#[test]
fn every_log_level_names_its_filter() {
    assert_eq!(LogLevel::Trace.filter(), LevelFilter::TRACE);
    assert_eq!(LogLevel::Debug.filter(), LevelFilter::DEBUG);
    assert_eq!(LogLevel::Info.filter(), LevelFilter::INFO);
    assert_eq!(LogLevel::Warn.filter(), LevelFilter::WARN);
    assert_eq!(LogLevel::Error.filter(), LevelFilter::ERROR);
}
