use super::*;

#[test]
fn a_plain_lowercase_name_is_a_schema() {
    for name in [
        "ostrel",
        "tenant_a",
        "_internal",
        "a1",
        "o",
        &"a".repeat(63),
    ] {
        let schema = SchemaName::new(name).expect(name);

        assert_eq!(schema.as_str(), name);
    }
}

#[test]
fn a_name_that_is_not_a_plain_identifier_is_refused() {
    let refused = [
        "",
        "Ostrel",
        "1ostrel",
        "os-trel",
        "os trel",
        "ostrel\"",
        "ostrel;drop",
        "pg_catalog",
        "pg_",
        "öl",
        &"a".repeat(64),
    ];

    for name in refused {
        let error = SchemaName::new(name).expect_err(name);

        assert_eq!(
            error,
            SchemaNameError {
                name: name.to_owned()
            },
            "{name:?}"
        );
    }
}

#[test]
fn a_refused_name_says_the_rule() {
    let error = SchemaName::new("Bad").unwrap_err();

    assert_eq!(
        error.to_string(),
        "backend.postgres.schema \"Bad\" is not a plain identifier: it is 1 to 63 bytes, begins with a lowercase letter or an underscore, holds only lowercase letters, digits and underscores, and does not begin with pg_"
    );
}

#[test]
fn a_schema_quotes_as_an_identifier_and_as_a_literal() {
    let schema = SchemaName::new("tenant_a").unwrap();

    assert_eq!(schema.quoted(), "\"tenant_a\"");
    assert_eq!(schema.literal(), "'tenant_a'");
}
