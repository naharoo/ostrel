use super::*;

#[test]
fn rust_parameters_carry_the_messages_path() {
    let parameters: RustStubParameters = "lang=rust,rust_messages_path=crate::pb"
        .parse()
        .expect("the parameters parse");

    assert_eq!(parameters.messages_path().as_str(), "crate::pb");
}

#[test]
fn the_order_of_the_parameters_does_not_matter() {
    let parameters: RustStubParameters = "rust_messages_path=crate::pb,lang=rust"
        .parse()
        .expect("the parameters parse");

    assert_eq!(parameters.messages_path().as_str(), "crate::pb");
}

#[test]
fn a_parameter_string_without_a_language_names_the_missing_parameter() {
    assert_eq!(
        "rust_messages_path=crate::pb".parse::<RustStubParameters>(),
        Err(ParameterError::Missing { parameter: LANG })
    );
}

#[test]
fn an_empty_parameter_string_names_the_missing_language() {
    assert_eq!(
        "".parse::<RustStubParameters>(),
        Err(ParameterError::Missing { parameter: LANG })
    );
}

#[test]
fn rust_without_a_messages_path_names_the_missing_parameter() {
    assert_eq!(
        "lang=rust".parse::<RustStubParameters>(),
        Err(ParameterError::Missing {
            parameter: RUST_MESSAGES_PATH
        })
    );
}

#[test]
fn an_unknown_parameter_is_named() {
    assert_eq!(
        "lang=rust,rust_messages_path=crate::pb,verbose=1".parse::<RustStubParameters>(),
        Err(ParameterError::Unknown {
            parameter: "verbose".to_owned()
        })
    );
}

#[test]
fn a_repeated_parameter_is_refused() {
    assert_eq!(
        "lang=rust,lang=rust".parse::<RustStubParameters>(),
        Err(ParameterError::Repeated { parameter: LANG })
    );
    assert_eq!(
        "lang=rust,rust_messages_path=crate::pb,rust_messages_path=crate::pb"
            .parse::<RustStubParameters>(),
        Err(ParameterError::Repeated {
            parameter: RUST_MESSAGES_PATH
        })
    );
}

#[test]
fn an_entry_without_a_name_is_malformed() {
    assert_eq!(
        "=rust".parse::<RustStubParameters>(),
        Err(ParameterError::Malformed {
            entry: "=rust".to_owned()
        })
    );
    assert_eq!(
        "lang=rust,,rust_messages_path=crate::pb".parse::<RustStubParameters>(),
        Err(ParameterError::Malformed {
            entry: String::new()
        })
    );
}

#[test]
fn a_name_without_a_value_is_malformed() {
    assert_eq!(
        "lang".parse::<RustStubParameters>(),
        Err(ParameterError::Malformed {
            entry: "lang".to_owned()
        })
    );
}

#[test]
fn an_unknown_language_is_named() {
    assert_eq!(
        "lang=klingon".parse::<RustStubParameters>(),
        Err(ParameterError::Language(UnknownLanguage {
            value: "klingon".to_owned()
        }))
    );
}

#[test]
fn an_empty_language_is_unknown() {
    assert_eq!(
        "lang=".parse::<RustStubParameters>(),
        Err(ParameterError::Language(UnknownLanguage {
            value: String::new()
        }))
    );
}

#[test]
fn a_language_is_case_sensitive() {
    assert_eq!(
        "lang=Rust".parse::<RustStubParameters>(),
        Err(ParameterError::Language(UnknownLanguage {
            value: "Rust".to_owned()
        }))
    );
}

#[test]
fn a_language_without_a_generator_is_refused() {
    for (value, language) in [
        ("java", Language::Java),
        ("ts", Language::TypeScript),
        ("python", Language::Python),
    ] {
        assert_eq!(
            format!("lang={value}").parse::<RustStubParameters>(),
            Err(ParameterError::Unsupported { language })
        );
    }
}

#[test]
fn a_parameter_of_another_language_contradicts_rust() {
    for (entry, parameter, language) in [
        ("java_package=io.acme.orders", JAVA_PACKAGE, Language::Java),
        (
            "ts_import_extension=.js",
            TS_IMPORT_EXTENSION,
            Language::TypeScript,
        ),
        (
            "python_package=acme.orders",
            PYTHON_PACKAGE,
            Language::Python,
        ),
    ] {
        assert_eq!(
            format!("lang=rust,rust_messages_path=crate::pb,{entry}").parse::<RustStubParameters>(),
            Err(ParameterError::Foreign {
                parameter,
                language
            })
        );
    }
}

#[test]
fn an_unsupported_language_is_reported_before_its_own_parameters() {
    assert_eq!(
        "lang=java,java_package=io.acme.orders".parse::<RustStubParameters>(),
        Err(ParameterError::Unsupported {
            language: Language::Java
        })
    );
}

#[test]
fn an_unknown_parameter_is_reported_before_a_missing_language() {
    assert_eq!(
        "verbose=1".parse::<RustStubParameters>(),
        Err(ParameterError::Unknown {
            parameter: "verbose".to_owned()
        })
    );
}

#[test]
fn a_messages_path_may_start_at_the_crate_at_a_parent_or_at_the_module() {
    for path in [
        "crate::pb",
        "super::super::pb",
        "self::pb",
        "pb",
        "pb::acme",
    ] {
        let parameters: RustStubParameters = format!("lang=rust,rust_messages_path={path}")
            .parse()
            .expect("the parameters parse");

        assert_eq!(parameters.messages_path().as_str(), path);
    }
}

#[test]
fn an_empty_messages_path_is_refused() {
    assert_eq!(
        "lang=rust,rust_messages_path=".parse::<RustStubParameters>(),
        Err(ParameterError::MessagesPath(MessagesPathError::Empty))
    );
}

#[test]
fn a_messages_path_with_an_empty_segment_is_refused() {
    for path in ["crate::", "::pb", "crate::::pb"] {
        assert_eq!(
            format!("lang=rust,rust_messages_path={path}").parse::<RustStubParameters>(),
            Err(ParameterError::MessagesPath(
                MessagesPathError::EmptySegment
            ))
        );
    }
}

#[test]
fn a_messages_path_segment_must_be_a_rust_identifier() {
    for (path, segment) in [
        ("crate::0pb", "0pb"),
        ("crate::p b", "p b"),
        ("crate::p-b", "p-b"),
        ("crate::pb.acme", "pb.acme"),
    ] {
        assert_eq!(
            format!("lang=rust,rust_messages_path={path}").parse::<RustStubParameters>(),
            Err(ParameterError::MessagesPath(
                MessagesPathError::NotAnIdentifier {
                    segment: segment.to_owned()
                }
            ))
        );
    }
}

#[test]
fn a_value_keeps_every_equals_sign_after_the_first() {
    assert_eq!(
        "lang=rust,rust_messages_path=crate::pb=x".parse::<RustStubParameters>(),
        Err(ParameterError::MessagesPath(
            MessagesPathError::NotAnIdentifier {
                segment: "pb=x".to_owned()
            }
        ))
    );
}

#[test]
fn every_language_of_the_plugin_has_a_name() {
    for (language, name) in [
        (Language::Rust, "rust"),
        (Language::Java, "java"),
        (Language::TypeScript, "ts"),
        (Language::Python, "python"),
    ] {
        assert_eq!(language.as_str(), name);
        assert_eq!(name.parse::<Language>(), Ok(language));
    }
}

#[test]
fn every_parameter_error_says_what_to_change() {
    assert_eq!(
        ParameterError::Missing { parameter: LANG }.to_string(),
        "the parameter `lang` is required"
    );
    assert_eq!(
        ParameterError::Unknown {
            parameter: "verbose".to_owned()
        }
        .to_string(),
        "`verbose` is no parameter of protoc-gen-ostrel"
    );
    assert_eq!(
        ParameterError::Repeated { parameter: LANG }.to_string(),
        "the parameter `lang` is given more than once"
    );
    assert_eq!(
        ParameterError::Malformed {
            entry: "=rust".to_owned()
        }
        .to_string(),
        "`=rust` is no `name=value` parameter"
    );
    assert_eq!(
        ParameterError::Language(UnknownLanguage {
            value: "klingon".to_owned()
        })
        .to_string(),
        "`klingon` is no language of protoc-gen-ostrel; expected one of `rust`, `java`, `ts`, `python`"
    );
    assert_eq!(
        ParameterError::Unsupported {
            language: Language::Java
        }
        .to_string(),
        "this release of protoc-gen-ostrel generates no `java` stubs"
    );
    assert_eq!(
        ParameterError::Foreign {
            parameter: JAVA_PACKAGE,
            language: Language::Java
        }
        .to_string(),
        "the parameter `java_package` belongs to `lang=java`"
    );
    assert_eq!(
        ParameterError::MessagesPath(MessagesPathError::Empty).to_string(),
        "the parameter `rust_messages_path` is a Rust path: it is empty"
    );
}

#[test]
fn every_messages_path_error_says_what_to_change() {
    assert_eq!(MessagesPathError::Empty.to_string(), "it is empty");
    assert_eq!(
        MessagesPathError::EmptySegment.to_string(),
        "it has an empty segment between two `::`"
    );
    assert_eq!(
        MessagesPathError::NotAnIdentifier {
            segment: "0pb".to_owned()
        }
        .to_string(),
        "its segment `0pb` is no Rust identifier"
    );
}

#[test]
fn an_unknown_language_lists_the_languages_it_is_not() {
    assert_eq!(
        UnknownLanguage {
            value: "klingon".to_owned()
        }
        .to_string(),
        "`klingon` is no language of protoc-gen-ostrel; expected one of `rust`, `java`, `ts`, `python`"
    );
}
