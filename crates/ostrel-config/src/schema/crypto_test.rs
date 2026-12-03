use std::collections::BTreeMap;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{ConfigDuration, SecretRef};

#[test]
fn payload_encryption_is_off_by_default() {
    let crypto: CryptoConfig = parse_section("{}");
    assert_eq!(
        crypto.payload_encryption,
        PayloadEncryptionConfig {
            provider: KeyProviderKind::None,
            static_keys: None,
            aws_kms: None,
            dek_rotation: DekRotationConfig {
                max_age: ConfigDuration::from_hours(1),
                max_uses: 16_777_216
            },
            dek_cache: DekCacheConfig {
                max_entries: 10_000,
                ttl: ConfigDuration::from_mins(5)
            },
        }
    );
}

#[test]
fn every_provider_kind_is_accepted() {
    for (yaml, kind) in [
        ("provider: none\n", KeyProviderKind::None),
        ("provider: static\n", KeyProviderKind::Static),
        ("provider: aws-kms\n", KeyProviderKind::AwsKms),
    ] {
        let encryption: PayloadEncryptionConfig = parse_section(yaml);
        assert_eq!(encryption.provider, kind);
    }
}

#[test]
fn unknown_provider_kind_is_rejected() {
    let error = section_error::<PayloadEncryptionConfig>("provider: vault\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"vault\", expected one of `none`, `static`, `aws-kms`"
    );
}

#[test]
fn static_master_keys_are_a_secret_reference() {
    let encryption: PayloadEncryptionConfig =
        parse_section("provider: static\nstatic: { keys_env: OSTREL_PAYLOAD_KEYS }\n");
    assert_eq!(
        encryption.static_keys,
        Some(StaticKeysConfig {
            keys: SecretRef::Env("OSTREL_PAYLOAD_KEYS".to_owned())
        })
    );
}

#[test]
fn static_master_keys_reference_is_required() {
    let error = section_error::<PayloadEncryptionConfig>("static: {}\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: one of `keys_env` or `keys_file` is required"
    );
}

#[test]
fn inline_static_master_keys_are_rejected() {
    let error = section_error::<PayloadEncryptionConfig>("static: { keys: '{\"keys\":[]}' }\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `keys` must not hold a secret inline; reference it with `keys_env` or `keys_file`"
    );
}

#[test]
fn aws_kms_defaults_to_tenant_op_dek_scope() {
    let kms: AwsKmsConfig = parse_section("key_id: alias/ostrel-prod\n");
    assert_eq!(
        kms,
        AwsKmsConfig {
            key_id: "alias/ostrel-prod".to_owned(),
            region: None,
            dek_scope: DekScope::TenantOp,
            tenant_keys: BTreeMap::new(),
        }
    );
}

#[test]
fn aws_kms_reads_region_scope_and_tenant_keys() {
    let kms: AwsKmsConfig = parse_section(
        "key_id: k\nregion: eu-west-1\ndek_scope: tenant\ntenant_keys: { acme: \"arn:aws:kms:eu-west-1:1:key/a\" }\n",
    );
    assert_eq!(kms.region.as_deref(), Some("eu-west-1"));
    assert_eq!(kms.dek_scope, DekScope::Tenant);
    assert_eq!(
        kms.tenant_keys.get("acme").map(String::as_str),
        Some("arn:aws:kms:eu-west-1:1:key/a")
    );
}

#[test]
fn every_dek_scope_is_accepted() {
    for (yaml, scope) in [
        ("key_id: k\ndek_scope: cluster\n", DekScope::Cluster),
        ("key_id: k\ndek_scope: tenant\n", DekScope::Tenant),
        ("key_id: k\ndek_scope: tenant_op\n", DekScope::TenantOp),
    ] {
        let kms: AwsKmsConfig = parse_section(yaml);
        assert_eq!(kms.dek_scope, scope);
    }
}

#[test]
fn aws_kms_requires_key_id() {
    let error = section_error::<AwsKmsConfig>("region: eu-west-1\n");
    assert_eq!(error.message(), "missing field `key_id`");
}

#[test]
fn key_providers_are_named_as_in_config() {
    crate::test_support::assert_named(
        KeyProviderKind::ALL,
        KeyProviderKind::name,
        &["none", "static", "aws-kms"],
    );
}

#[test]
fn dek_scopes_are_named_as_in_config() {
    crate::test_support::assert_named(
        DekScope::ALL,
        DekScope::name,
        &["cluster", "tenant", "tenant_op"],
    );
}
