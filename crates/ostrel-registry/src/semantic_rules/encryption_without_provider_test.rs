use super::*;
use crate::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::test_contracts::{cel_compiler, described, fixture_method, from_op};
use crate::semantic_rules::{SemanticRule, SemanticRules, Severity};

const ENCRYPT_PATH: &str = "acme.orders.v1.Orders/Create#ostrel.op.encrypt_payloads";

const WITHOUT_PROVIDER: &str = "`encrypt_payloads` asks for the payloads of each call to be encrypted, but the cluster has no `crypto.payload_encryption` provider, so the op is invalid and every call to it ends `REJECTED/POLICY_INVALID`";

fn encrypting(value: bool) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.encrypt_payloads = from_op(value);
    policy
}

fn violations_of(policy: &EffectiveOpPolicy, payload_encryption: bool) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(&ResolvedOp::new(&method, policy), payload_encryption)
}

#[test]
fn an_op_that_encrypts_its_payloads_with_no_encryption_provider_breaks_the_rule() {
    assert_eq!(
        described(&violations_of(&encrypting(true), false)),
        [(
            SemanticRule::EncryptionWithoutProvider,
            ENCRYPT_PATH,
            WITHOUT_PROVIDER
        )]
    );
}

#[test]
fn an_op_that_encrypts_its_payloads_with_an_encryption_provider_breaks_nothing() {
    assert_eq!(violations_of(&encrypting(true), true), []);
}

#[test]
fn an_op_that_does_not_encrypt_its_payloads_breaks_nothing_whether_or_not_there_is_a_provider() {
    assert_eq!(violations_of(&encrypting(false), false), []);
    assert_eq!(violations_of(&encrypting(false), true), []);
}

#[test]
fn an_encrypt_payloads_set_by_the_service_or_the_cluster_breaks_the_rule_as_one_set_by_the_op_does()
{
    for layer in [SourceLayer::Service, SourceLayer::Cluster] {
        let mut policy = builtin_policy();
        policy.encrypt_payloads = Sourced::new(true, layer);

        assert_eq!(
            described(&violations_of(&policy, false)).len(),
            1,
            "{layer:?}"
        );
    }
}

#[test]
fn the_rule_is_an_error_that_rejects_the_contract() {
    let method = fixture_method("Create");
    let cel = cel_compiler();
    let policy = encrypting(true);

    let refused = SemanticRules::new(&cel, &[], &[])
        .with_payload_encryption(false)
        .check(&[ResolvedOp::new(&method, &policy)])
        .expect_err("an error rejects the contract");

    assert_eq!(
        SemanticRule::EncryptionWithoutProvider.severity(),
        Severity::Error
    );
    assert_eq!(
        refused
            .errors()
            .iter()
            .map(|violation| violation.rule)
            .collect::<Vec<_>>(),
        [SemanticRule::EncryptionWithoutProvider]
    );
}

#[test]
fn the_contract_is_accepted_where_a_provider_is_configured() {
    let method = fixture_method("Create");
    let cel = cel_compiler();
    let policy = encrypting(true);

    let accepted = SemanticRules::new(&cel, &[], &[])
        .with_payload_encryption(true)
        .check(&[ResolvedOp::new(&method, &policy)]);

    assert_eq!(accepted, Ok(Vec::new()));
}
