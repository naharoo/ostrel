use super::*;

#[test]
fn default_json_name_of_snake_case_name_is_lower_camel_case() {
    assert_eq!(default_json_name("field_name1"), "fieldName1");
}

#[test]
fn default_json_name_keeps_a_camel_case_name() {
    assert_eq!(default_json_name("fieldName2"), "fieldName2");
}

#[test]
fn default_json_name_never_lowercases_the_first_letter() {
    assert_eq!(default_json_name("FieldName3"), "FieldName3");
}

#[test]
fn default_json_name_capitalizes_the_letter_after_a_leading_underscore() {
    assert_eq!(default_json_name("_field_name4"), "FieldName4");
}

#[test]
fn default_json_name_keeps_upper_case_letters_and_drops_underscores() {
    assert_eq!(default_json_name("FIELD_NAME5"), "FIELDNAME5");
}

#[test]
fn default_json_name_drops_a_trailing_underscore() {
    assert_eq!(default_json_name("field_"), "field");
}

#[test]
fn default_json_name_treats_consecutive_underscores_as_one() {
    assert_eq!(default_json_name("field__name"), "fieldName");
}

#[test]
fn default_json_name_drops_leading_and_trailing_runs_of_underscores() {
    assert_eq!(default_json_name("__field__name__"), "FieldName");
}

#[test]
fn default_json_name_leaves_a_digit_after_an_underscore_unchanged() {
    assert_eq!(default_json_name("field_1name"), "field1name");
}

#[test]
fn default_json_name_capitalizes_only_the_letter_right_after_an_underscore() {
    assert_eq!(default_json_name("field_1_name"), "field1Name");
}

#[test]
fn default_json_name_capitalizes_single_letter_segments() {
    assert_eq!(default_json_name("f_i_e_l_d"), "fIELD");
}

#[test]
fn default_json_name_of_an_empty_name_is_empty() {
    assert_eq!(default_json_name(""), "");
}

#[test]
fn default_json_name_of_only_underscores_is_empty() {
    assert_eq!(default_json_name("___"), "");
}
