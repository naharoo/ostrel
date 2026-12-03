use crate::ConfigDuration;

use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{
    AwsKmsConfig, ClusterConfig, Condition, DekScope, KeyProviderKind, StaticKeysConfig,
    ViolationKind,
};

fn static_keys() -> StaticKeysConfig {
    parse_section("keys_env: OSTREL_KEYS")
}

fn aws_kms(yaml: &str) -> AwsKmsConfig {
    parse_section(yaml)
}

fn with_provider(
    provider: KeyProviderKind,
    static_section: Option<StaticKeysConfig>,
    aws_kms_section: Option<AwsKmsConfig>,
) -> ClusterConfig {
    let mut config = valid_config();
    let encryption = &mut config.crypto.payload_encryption;
    encryption.provider = provider;
    encryption.static_keys = static_section;
    encryption.aws_kms = aws_kms_section;
    config
}

fn pairs<const N: usize>(items: [(&str, ViolationKind); N]) -> Vec<(String, ViolationKind)> {
    items.map(|(key, kind)| (key.to_owned(), kind)).to_vec()
}

#[test]
fn accepts_each_provider_with_its_section() {
    assert_eq!(
        violations(&with_provider(KeyProviderKind::None, None, None)),
        []
    );
    assert_eq!(
        violations(&with_provider(
            KeyProviderKind::Static,
            Some(static_keys()),
            None
        )),
        []
    );
    assert_eq!(
        violations(&with_provider(
            KeyProviderKind::AwsKms,
            None,
            Some(aws_kms("key_id: alias/ostrel"))
        )),
        []
    );
}

#[test]
fn provider_none_rejects_provider_sections() {
    let config = with_provider(
        KeyProviderKind::None,
        Some(static_keys()),
        Some(aws_kms("key_id: alias/ostrel")),
    );
    let not_allowed = ViolationKind::NotAllowed {
        when: Condition::KeyProviderIs(KeyProviderKind::None),
    };
    assert_eq!(
        violations(&config),
        pairs([
            ("crypto.payload_encryption.static", not_allowed.clone()),
            ("crypto.payload_encryption.aws_kms", not_allowed),
        ])
    );
}

#[test]
fn static_provider_requires_static_and_rejects_aws_kms() {
    let config = with_provider(
        KeyProviderKind::Static,
        None,
        Some(aws_kms("key_id: alias/ostrel")),
    );
    let when = Condition::KeyProviderIs(KeyProviderKind::Static);
    assert_eq!(
        violations(&config),
        pairs([
            (
                "crypto.payload_encryption.static",
                ViolationKind::Required { when }
            ),
            (
                "crypto.payload_encryption.aws_kms",
                ViolationKind::NotAllowed { when }
            ),
        ])
    );
}

#[test]
fn aws_kms_provider_requires_aws_kms_and_rejects_static() {
    let config = with_provider(KeyProviderKind::AwsKms, Some(static_keys()), None);
    let when = Condition::KeyProviderIs(KeyProviderKind::AwsKms);
    assert_eq!(
        violations(&config),
        pairs([
            (
                "crypto.payload_encryption.static",
                ViolationKind::NotAllowed { when }
            ),
            (
                "crypto.payload_encryption.aws_kms",
                ViolationKind::Required { when }
            ),
        ])
    );
}

#[test]
fn tenant_keys_require_a_tenant_dek_scope() {
    let config = with_provider(
        KeyProviderKind::AwsKms,
        None,
        Some(aws_kms(
            "{ key_id: alias/ostrel, dek_scope: cluster, tenant_keys: { acme: alias/acme } }",
        )),
    );
    assert_eq!(
        violations(&config),
        violation(
            "crypto.payload_encryption.aws_kms.tenant_keys",
            ViolationKind::NotAllowed {
                when: Condition::DekScopeIs(DekScope::Cluster)
            }
        )
    );
}

#[test]
fn tenant_keys_pass_with_tenant_and_tenant_op_scopes() {
    for scope in ["tenant", "tenant_op"] {
        let config = with_provider(
            KeyProviderKind::AwsKms,
            None,
            Some(aws_kms(&format!(
                "{{ key_id: alias/ostrel, dek_scope: {scope}, tenant_keys: {{ acme: alias/acme }} }}"
            ))),
        );
        assert_eq!(violations(&config), [], "{scope}");
    }
}

#[test]
fn cluster_scope_without_tenant_keys_passes() {
    let config = with_provider(
        KeyProviderKind::AwsKms,
        None,
        Some(aws_kms("{ key_id: alias/ostrel, dek_scope: cluster }")),
    );
    assert_eq!(violations(&config), []);
}

#[test]
fn rejects_empty_key_ids_and_region() {
    let config = with_provider(
        KeyProviderKind::AwsKms,
        None,
        Some(aws_kms(
            "{ key_id: \"\", region: \"\", tenant_keys: { acme: \"\" } }",
        )),
    );
    assert_eq!(
        violations(&config),
        pairs([
            (
                "crypto.payload_encryption.aws_kms.key_id",
                ViolationKind::Empty
            ),
            (
                "crypto.payload_encryption.aws_kms.region",
                ViolationKind::Empty
            ),
            (
                "crypto.payload_encryption.aws_kms.tenant_keys.acme",
                ViolationKind::Empty
            ),
        ])
    );
}

#[test]
fn rejects_zero_dek_rotation_and_cache_settings() {
    let mut config = valid_config();
    let encryption = &mut config.crypto.payload_encryption;
    encryption.dek_rotation.max_age = ConfigDuration::ZERO;
    encryption.dek_rotation.max_uses = 0;
    encryption.dek_cache.max_entries = 0;
    encryption.dek_cache.ttl = ConfigDuration::ZERO;
    assert_eq!(
        violations(&config),
        pairs([
            (
                "crypto.payload_encryption.dek_rotation.max_age",
                ViolationKind::NotPositive
            ),
            (
                "crypto.payload_encryption.dek_rotation.max_uses",
                ViolationKind::NotPositive
            ),
            (
                "crypto.payload_encryption.dek_cache.max_entries",
                ViolationKind::NotPositive
            ),
            (
                "crypto.payload_encryption.dek_cache.ttl",
                ViolationKind::NotPositive
            ),
        ])
    );
}
