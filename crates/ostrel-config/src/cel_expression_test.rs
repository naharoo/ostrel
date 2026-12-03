use super::*;

#[test]
fn keeps_the_source_text_unchanged() {
    assert_eq!(CelExpression::new(" a == b ").as_str(), " a == b ");
}

#[test]
fn reads_a_yaml_string_as_its_source_text() {
    assert_eq!(
        crate::yaml::from_yaml_str::<CelExpression>("\"claims.sub != ''\""),
        Ok(CelExpression::new("claims.sub != ''"))
    );
}

#[test]
fn rejects_a_yaml_sequence() {
    let error = crate::yaml::from_yaml_str::<CelExpression>("[a]").unwrap_err();
    assert_eq!(error.message(), "expected string scalar");
}
