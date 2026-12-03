use super::{Condition, Report, ViolationKind};
use crate::{AwsKmsConfig, DekScope, KeyProviderKind, PayloadEncryptionConfig};

const SECTION: &str = "crypto.payload_encryption";

pub(super) fn check(encryption: &PayloadEncryptionConfig, report: &mut Report) {
    let provider = encryption.provider;
    check_provider_section(
        "static",
        provider,
        KeyProviderKind::Static,
        encryption.static_keys.is_some(),
        report,
    );
    check_provider_section(
        "aws_kms",
        provider,
        KeyProviderKind::AwsKms,
        encryption.aws_kms.is_some(),
        report,
    );
    if let Some(aws_kms) = &encryption.aws_kms {
        check_aws_kms(aws_kms, report);
    }
    report.positive_duration(
        format!("{SECTION}.dek_rotation.max_age"),
        encryption.dek_rotation.max_age,
    );
    report.positive(
        format!("{SECTION}.dek_rotation.max_uses"),
        encryption.dek_rotation.max_uses,
    );
    report.positive(
        format!("{SECTION}.dek_cache.max_entries"),
        encryption.dek_cache.max_entries,
    );
    report.positive_duration(format!("{SECTION}.dek_cache.ttl"), encryption.dek_cache.ttl);
}

fn check_provider_section(
    section: &str,
    provider: KeyProviderKind,
    owner: KeyProviderKind,
    present: bool,
    report: &mut Report,
) {
    let when = Condition::KeyProviderIs(provider);
    let key = format!("{SECTION}.{section}");
    match (provider == owner, present) {
        (true, false) => report.push(key, ViolationKind::Required { when }),
        (false, true) => report.push(key, ViolationKind::NotAllowed { when }),
        (true, true) | (false, false) => {}
    }
}

fn check_aws_kms(aws_kms: &AwsKmsConfig, report: &mut Report) {
    let key = format!("{SECTION}.aws_kms");
    report.non_empty(format!("{key}.key_id"), &aws_kms.key_id);
    if let Some(region) = &aws_kms.region {
        report.non_empty(format!("{key}.region"), region);
    }
    let tenant_keys_allowed = match aws_kms.dek_scope {
        DekScope::Cluster => false,
        DekScope::Tenant | DekScope::TenantOp => true,
    };
    if !aws_kms.tenant_keys.is_empty() && !tenant_keys_allowed {
        report.push(
            format!("{key}.tenant_keys"),
            ViolationKind::NotAllowed {
                when: Condition::DekScopeIs(aws_kms.dek_scope),
            },
        );
    }
    for (tenant, key_id) in &aws_kms.tenant_keys {
        report.non_empty(format!("{key}.tenant_keys.{tenant}"), key_id);
    }
}

#[cfg(test)]
#[path = "crypto_test.rs"]
mod crypto_test;
