use ostrel_backend::types::RevisionNumber;
use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;

use super::*;
use crate::breaking_changes::BreakingChangeKind;
use crate::contract_descriptor::ElementPath;
use crate::contract_descriptor::test_support::op;
use crate::pipeline::test_support::{V1, orders_set};
use crate::schema_validation::IgnoredValidateRule;
use crate::semantic_rules::{SemanticRule, SemanticViolation};

fn report(previous: Option<u32>) -> CheckReport {
    CheckReport {
        content_hash: canonicalize(&orders_set(V1))
            .unwrap()
            .content_hash()
            .clone(),
        previous: previous.map(|number| RevisionNumber::try_from(number).unwrap()),
        warnings: vec![],
        removed_ops: vec![],
        forced_changes: vec![],
    }
}

fn change(path: &str) -> BreakingChange {
    BreakingChange {
        path: ElementPath::literal(path),
        kind: BreakingChangeKind::MessageDeleted,
    }
}

#[test]
fn the_first_revision_says_so() {
    assert_eq!(report(None).change_summary(), "first revision");
}

#[test]
fn a_compatible_revision_names_the_revision_it_was_checked_against() {
    assert_eq!(
        report(Some(3)).change_summary(),
        "compatible with revision 3"
    );
}

#[test]
fn removed_ops_are_listed() {
    let report = CheckReport {
        removed_ops: vec![op("a.v1.S/One"), op("a.v1.S/Two")],
        ..report(Some(3))
    };

    assert_eq!(
        report.change_summary(),
        "compatible with revision 3; removed ops: a.v1.S/One, a.v1.S/Two"
    );
}

#[test]
fn forced_changes_are_listed_with_the_removed_ops() {
    let report = CheckReport {
        removed_ops: vec![op("a.v1.S/One")],
        forced_changes: vec![change("a.v1.A"), change("a.v1.B")],
        ..report(Some(3))
    };

    assert_eq!(
        report.change_summary(),
        "forced over 2 breaking changes from revision 3: MESSAGE_DELETED at a.v1.A: the message was deleted; \
         MESSAGE_DELETED at a.v1.B: the message was deleted; removed ops: a.v1.S/One"
    );
}

#[test]
fn a_report_is_forced_only_when_it_overrode_breaking_changes() {
    let forced = CheckReport {
        forced_changes: vec![change("a.v1.A")],
        ..report(Some(1))
    };

    assert_eq!(
        (report(Some(1)).is_forced(), forced.is_forced()),
        (false, true)
    );
}

#[test]
fn warnings_show_the_problem_they_wrap() {
    let semantic = SemanticViolation {
        rule: SemanticRule::RedeliveriesAloOnly,
        path: ElementPath::literal("a.v1.S/M#ostrel.op.max_redeliveries"),
        message: "ignored".to_owned(),
    };
    let ignored = IgnoredValidateRule {
        path: ElementPath::literal("a.v1.M.id"),
        rule: "string.prefix".to_owned(),
    };

    assert_eq!(
        [
            PushWarning::Semantic(semantic.clone()).to_string(),
            PushWarning::ValidateRuleIgnored(ignored.clone()).to_string(),
        ],
        [semantic.to_string(), ignored.to_string()]
    );
}
