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
fn every_language_has_a_generator_and_its_parameters_are_the_ones_of_its_own() {
    assert!(matches!(
        "lang=rust,rust_messages_path=crate::pb".parse::<StubParameters>(),
        Ok(StubParameters::Rust(_))
    ));
    assert!(matches!(
        "lang=java,java_package=io.acme.orders".parse::<StubParameters>(),
        Ok(StubParameters::Java(_))
    ));
    assert!(matches!(
        "lang=ts".parse::<StubParameters>(),
        Ok(StubParameters::TypeScript(_))
    ));
    assert!(matches!(
        "lang=python".parse::<StubParameters>(),
        Ok(StubParameters::Python(_))
    ));
}

#[test]
fn the_parameters_of_one_language_are_refused_by_the_parser_of_another() {
    for (parameter, expected, given) in [
        (
            "lang=java,java_package=io.acme",
            Language::Rust,
            Language::Java,
        ),
        ("lang=ts", Language::Rust, Language::TypeScript),
        ("lang=python", Language::Rust, Language::Python),
    ] {
        assert_eq!(
            parameter.parse::<RustStubParameters>(),
            Err(ParameterError::WrongLanguage { expected, given })
        );
    }
    assert_eq!(
        "lang=rust,rust_messages_path=crate::pb".parse::<JavaStubParameters>(),
        Err(ParameterError::WrongLanguage {
            expected: Language::Java,
            given: Language::Rust
        })
    );
    assert_eq!(
        "lang=java".parse::<TsStubParameters>(),
        Err(ParameterError::WrongLanguage {
            expected: Language::TypeScript,
            given: Language::Java
        })
    );
    assert_eq!(
        "lang=ts".parse::<PythonStubParameters>(),
        Err(ParameterError::WrongLanguage {
            expected: Language::Python,
            given: Language::TypeScript
        })
    );
}

#[test]
fn a_java_invocation_may_name_the_package_of_its_stubs_and_has_a_default_without_one() {
    let named: JavaStubParameters = "lang=java,java_package=io.acme.orders"
        .parse()
        .expect("the parameters parse");
    let unnamed: JavaStubParameters = "lang=java".parse().expect("the parameters parse");

    assert_eq!(
        named.package().map(JavaPackage::as_str),
        Some("io.acme.orders")
    );
    assert_eq!(unnamed.package(), None);
}

#[test]
fn a_java_package_is_dotted_java_identifiers_none_of_them_a_keyword() {
    for (package, error) in [
        ("", JavaPackageError::Empty),
        ("io..acme", JavaPackageError::EmptySegment),
        (".io", JavaPackageError::EmptySegment),
        ("io.", JavaPackageError::EmptySegment),
        (
            "io.1acme",
            JavaPackageError::NotAnIdentifier {
                segment: "1acme".to_owned(),
            },
        ),
        (
            "io.ac-me",
            JavaPackageError::NotAnIdentifier {
                segment: "ac-me".to_owned(),
            },
        ),
        (
            "io.class",
            JavaPackageError::Keyword {
                segment: "class".to_owned(),
            },
        ),
        (
            "null.acme",
            JavaPackageError::Keyword {
                segment: "null".to_owned(),
            },
        ),
    ] {
        assert_eq!(
            format!("lang=java,java_package={package}").parse::<JavaStubParameters>(),
            Err(ParameterError::JavaPackage(error)),
            "{package}"
        );
    }
}

#[test]
fn a_java_package_may_hold_digits_underscores_and_dollars_after_its_first_character() {
    for package in ["io", "io.acme_2.orders", "$io._x9", "Io.Acme"] {
        let parameters: JavaStubParameters = format!("lang=java,java_package={package}")
            .parse()
            .expect("the parameters parse");

        assert_eq!(parameters.package().map(JavaPackage::as_str), Some(package));
    }
}

#[test]
fn a_typescript_invocation_imports_with_js_unless_it_says_none() {
    let default: TsStubParameters = "lang=ts".parse().expect("the parameters parse");
    let js: TsStubParameters = "lang=ts,ts_import_extension=.js"
        .parse()
        .expect("the parameters parse");
    let none: TsStubParameters = "lang=ts,ts_import_extension=none"
        .parse()
        .expect("the parameters parse");

    assert_eq!(default.import_extension(), TsImportExtension::Js);
    assert_eq!(js.import_extension(), TsImportExtension::Js);
    assert_eq!(none.import_extension(), TsImportExtension::None);
    assert_eq!(TsImportExtension::Js.suffix(), ".js");
    assert_eq!(TsImportExtension::None.suffix(), "");
}

#[test]
fn a_typescript_import_extension_other_than_js_or_none_is_refused() {
    for value in [".mjs", "js", "", ".ts", "None"] {
        assert_eq!(
            format!("lang=ts,ts_import_extension={value}").parse::<TsStubParameters>(),
            Err(ParameterError::TsImportExtension {
                value: value.to_owned()
            })
        );
    }
}

#[test]
fn a_python_invocation_may_name_the_package_of_its_messages_and_has_a_default_without_one() {
    let named: PythonStubParameters = "lang=python,python_package=gen.acme"
        .parse()
        .expect("the parameters parse");
    let unnamed: PythonStubParameters = "lang=python".parse().expect("the parameters parse");

    assert_eq!(named.package().map(PythonPackage::as_str), Some("gen.acme"));
    assert_eq!(unnamed.package(), None);
}

#[test]
fn a_python_package_is_dotted_python_identifiers_none_of_them_a_keyword() {
    for (package, error) in [
        ("", PythonPackageError::Empty),
        ("gen..acme", PythonPackageError::EmptySegment),
        (
            "gen.1acme",
            PythonPackageError::NotAnIdentifier {
                segment: "1acme".to_owned(),
            },
        ),
        (
            "gen.ac-me",
            PythonPackageError::NotAnIdentifier {
                segment: "ac-me".to_owned(),
            },
        ),
        (
            "gen.class",
            PythonPackageError::Keyword {
                segment: "class".to_owned(),
            },
        ),
        (
            "None.acme",
            PythonPackageError::Keyword {
                segment: "None".to_owned(),
            },
        ),
    ] {
        assert_eq!(
            format!("lang=python,python_package={package}").parse::<PythonStubParameters>(),
            Err(ParameterError::PythonPackage(error)),
            "{package}"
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
fn a_parameter_of_another_language_contradicts_java_typescript_and_python() {
    for (parameter, foreign, owner) in [
        (
            "lang=java,rust_messages_path=crate::pb",
            RUST_MESSAGES_PATH,
            Language::Rust,
        ),
        (
            "lang=java,ts_import_extension=.js",
            TS_IMPORT_EXTENSION,
            Language::TypeScript,
        ),
        ("lang=ts,java_package=io.acme", JAVA_PACKAGE, Language::Java),
        (
            "lang=ts,python_package=acme",
            PYTHON_PACKAGE,
            Language::Python,
        ),
        (
            "lang=python,java_package=io.acme",
            JAVA_PACKAGE,
            Language::Java,
        ),
        (
            "lang=python,rust_messages_path=crate::pb",
            RUST_MESSAGES_PATH,
            Language::Rust,
        ),
    ] {
        assert_eq!(
            parameter.parse::<StubParameters>(),
            Err(ParameterError::Foreign {
                parameter: foreign,
                language: owner
            }),
            "{parameter}"
        );
    }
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
        ParameterError::WrongLanguage {
            expected: Language::Rust,
            given: Language::Java
        }
        .to_string(),
        "the parameter `lang` is `java`, which is no `rust` invocation"
    );
    assert_eq!(
        ParameterError::JavaPackage(JavaPackageError::Empty).to_string(),
        "the parameter `java_package` is a Java package: it is empty"
    );
    assert_eq!(
        ParameterError::PythonPackage(PythonPackageError::Keyword {
            segment: "class".to_owned()
        })
        .to_string(),
        "the parameter `python_package` is a Python package: its segment `class` is a Python keyword"
    );
    assert_eq!(
        ParameterError::TsImportExtension {
            value: ".mjs".to_owned()
        }
        .to_string(),
        "the parameter `ts_import_extension` is `.mjs`; expected `.js` or `none`"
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

#[test]
fn every_package_error_says_what_to_change() {
    assert_eq!(JavaPackageError::Empty.to_string(), "it is empty");
    assert_eq!(
        JavaPackageError::EmptySegment.to_string(),
        "it has an empty segment between two `.`"
    );
    assert_eq!(
        JavaPackageError::NotAnIdentifier {
            segment: "1a".to_owned()
        }
        .to_string(),
        "its segment `1a` is no Java identifier"
    );
    assert_eq!(
        JavaPackageError::Keyword {
            segment: "int".to_owned()
        }
        .to_string(),
        "its segment `int` is a Java keyword"
    );
    assert_eq!(PythonPackageError::Empty.to_string(), "it is empty");
    assert_eq!(
        PythonPackageError::EmptySegment.to_string(),
        "it has an empty segment between two `.`"
    );
    assert_eq!(
        PythonPackageError::NotAnIdentifier {
            segment: "1a".to_owned()
        }
        .to_string(),
        "its segment `1a` is no Python identifier"
    );
}

#[test]
fn the_module_a_stub_is_appended_to_reaches_its_messages_through_self() {
    assert_eq!(MessagesPath::this_module().as_str(), "self");
    assert_eq!(
        "self".parse::<MessagesPath>().expect("self is a path"),
        MessagesPath::this_module()
    );
}
