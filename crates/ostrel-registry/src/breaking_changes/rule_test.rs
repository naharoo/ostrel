use std::collections::BTreeSet;

use super::*;

#[test]
fn every_rule_has_its_normative_code() {
    let codes: Vec<(BreakingRule, &str)> = BreakingRule::ALL
        .iter()
        .map(|rule| (*rule, rule.code()))
        .collect();

    assert_eq!(
        codes,
        vec![
            (BreakingRule::MessageDeleted, "MESSAGE_DELETED"),
            (BreakingRule::FieldDeleted, "FIELD_DELETED"),
            (BreakingRule::FieldNumberReused, "FIELD_NUMBER_REUSED"),
            (BreakingRule::FieldTypeChanged, "FIELD_TYPE_CHANGED"),
            (
                BreakingRule::FieldCardinalityChanged,
                "FIELD_CARDINALITY_CHANGED"
            ),
            (BreakingRule::FieldNameChanged, "FIELD_NAME_CHANGED"),
            (BreakingRule::FieldOneofChanged, "FIELD_ONEOF_CHANGED"),
            (BreakingRule::EnumDeleted, "ENUM_DELETED"),
            (BreakingRule::EnumValueDeleted, "ENUM_VALUE_DELETED"),
            (BreakingRule::EnumValueChanged, "ENUM_VALUE_CHANGED"),
            (BreakingRule::RpcTypesChanged, "RPC_TYPES_CHANGED"),
            (
                BreakingRule::ExchangePatternChanged,
                "EXCHANGE_PATTERN_CHANGED"
            ),
            (BreakingRule::DispatchChanged, "DISPATCH_CHANGED"),
            (BreakingRule::RpcDeleted, "RPC_DELETED"),
        ]
    );
}

#[test]
fn rule_codes_are_unique() {
    let codes: BTreeSet<&str> = BreakingRule::ALL.iter().map(|rule| rule.code()).collect();

    assert_eq!(codes.len(), BreakingRule::ALL.len());
}

#[test]
fn rule_displays_as_its_code() {
    assert_eq!(
        BreakingRule::FieldNumberReused.to_string(),
        "FIELD_NUMBER_REUSED"
    );
}
