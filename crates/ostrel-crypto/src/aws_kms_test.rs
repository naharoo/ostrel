use aws_sdk_kms::operation::generate_data_key::GenerateDataKeyError;

use super::*;

fn settings(tenant_keys: &[(&str, &str)]) -> AwsKmsSettings {
    AwsKmsSettings {
        cluster: "prod".to_owned(),
        key_id: "alias/ostrel".to_owned(),
        tenant_keys: tenant_keys
            .iter()
            .map(|(tenant, key)| ((*tenant).to_owned(), (*key).to_owned()))
            .collect(),
    }
}

#[test]
fn a_tenant_with_a_key_uses_it_and_every_other_scope_the_default() {
    let settings = settings(&[("acme", "key-acme")]);

    assert_eq!(
        settings.key_for(&DekScope::of(ostrel_config::DekScope::Tenant, "acme", "op")),
        "key-acme"
    );
    assert_eq!(
        settings.key_for(&DekScope::of(
            ostrel_config::DekScope::Tenant,
            "globex",
            "op"
        )),
        "alias/ostrel"
    );
    assert_eq!(settings.key_for(&DekScope::cluster()), "alias/ostrel");
}

#[test]
fn the_context_names_the_cluster_and_the_tenant_and_op_of_the_scope() {
    let settings = settings(&[]);

    let context = settings.context_of(&DekScope::of(
        ostrel_config::DekScope::TenantOp,
        "acme",
        "charge",
    ));

    assert_eq!(
        context,
        HashMap::from([
            ("ostrel:cluster".to_owned(), "prod".to_owned()),
            ("ostrel:tenant".to_owned(), "acme".to_owned()),
            ("ostrel:op".to_owned(), "charge".to_owned()),
        ])
    );
}

#[test]
fn only_throttling_and_the_codes_that_say_to_try_again_are_not_refusals() {
    assert_eq!(
        outcome_of_code("ThrottlingException", Some(400)),
        KmsOutcome::Throttled
    );
    assert_eq!(
        outcome_of_code("RequestLimitExceeded", Some(400)),
        KmsOutcome::Throttled
    );
    for code in [
        "KMSInternalException",
        "DependencyTimeoutException",
        "KeyUnavailableException",
    ] {
        assert_eq!(
            outcome_of_code(code, Some(400)),
            KmsOutcome::Unavailable,
            "{code}"
        );
    }
    for code in [
        "DisabledException",
        "NotFoundException",
        "KMSInvalidStateException",
        "InvalidCiphertextException",
        "IncorrectKeyException",
        "SomethingNew",
    ] {
        assert_eq!(
            outcome_of_code(code, Some(400)),
            KmsOutcome::Refused,
            "{code}"
        );
    }
}

#[test]
fn an_unknown_code_with_a_server_status_is_worth_asking_again_and_one_without_a_status_is_not() {
    assert_eq!(
        outcome_of_code("SomethingNew", Some(500)),
        KmsOutcome::Unavailable
    );
    assert_eq!(
        outcome_of_code("SomethingNew", Some(499)),
        KmsOutcome::Refused
    );
    assert_eq!(outcome_of_code("SomethingNew", None), KmsOutcome::Refused);
}

#[test]
fn a_key_that_is_not_32_bytes_is_refused_with_its_length() {
    assert_eq!(
        plain_of(&[0u8; 31]).expect_err("short"),
        ProviderError::Refused {
            reason: "KMS returned a key of 31 bytes, not 32".to_owned()
        }
    );
    assert_eq!(plain_of(&[7u8; 32]).expect("32").as_bytes(), &[7u8; 32]);
}

#[test]
fn only_a_scope_of_a_tenant_with_a_key_of_its_own_is_tenant_keyed() {
    let settings = settings(&[("acme", "key-acme")]);

    assert!(settings.is_tenant_keyed(&DekScope::of(ostrel_config::DekScope::Tenant, "acme", "op")));
    assert!(settings.is_tenant_keyed(&DekScope::of(
        ostrel_config::DekScope::TenantOp,
        "acme",
        "op"
    )));
    assert!(!settings.is_tenant_keyed(&DekScope::of(
        ostrel_config::DekScope::Tenant,
        "globex",
        "op"
    )));
    assert!(!settings.is_tenant_keyed(&DekScope::cluster()));
}

#[test]
fn a_credential_or_clock_error_is_asked_again_because_the_credentials_and_the_clock_heal() {
    for code in [
        "ExpiredTokenException",
        "UnrecognizedClientException",
        "InvalidSignatureException",
        "AccessDeniedException",
    ] {
        assert_eq!(
            outcome_of_code(code, Some(400)),
            KmsOutcome::Unavailable,
            "{code}"
        );
        assert_eq!(
            outcome_of_code(code, Some(403)),
            KmsOutcome::Unavailable,
            "{code}"
        );
    }
}

type Failed = SdkError<GenerateDataKeyError, HttpResponse>;

#[test]
fn a_request_the_sdk_could_not_build_is_a_refusal_because_asking_again_builds_the_same_request() {
    let unbuilt: Failed = SdkError::construction_failure("no key id");

    let (outcome, error) = classify(&unbuilt);

    assert_eq!(outcome, KmsOutcome::Refused);
    assert!(
        matches!(&error, ProviderError::Refused { reason } if reason.contains("no key id")),
        "{error:?}"
    );
}

#[test]
fn a_request_that_timed_out_is_unavailable() {
    let timed_out: Failed = SdkError::timeout_error("no answer");

    let (outcome, error) = classify(&timed_out);

    assert_eq!(outcome, KmsOutcome::Unavailable);
    assert!(
        matches!(&error, ProviderError::Unavailable { reason } if reason.contains("no answer")),
        "{error:?}"
    );
}
