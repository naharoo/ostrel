//! The enums of the public surface that a new language or a new option would extend are
//! `#[non_exhaustive]`: a downstream `match` must have a wildcard arm, or adding a variant breaks it.
//! Each arm below is unreachable, and so a compile error, while the enum is exhaustive.

#![deny(unreachable_patterns)]

use ostrel_codegen::parameters::{Language, StubParameters, TsImportExtension};

#[test]
fn a_match_over_the_language_needs_a_wildcard_arm() {
    let language = Language::Rust;
    let name = match language {
        Language::Rust => "rust",
        Language::Java => "java",
        Language::TypeScript => "ts",
        Language::Python => "python",
        _ => "another",
    };
    assert_eq!(name, "rust");
}

#[test]
fn a_match_over_the_import_extension_needs_a_wildcard_arm() {
    let name = match TsImportExtension::Js {
        TsImportExtension::Js => "js",
        TsImportExtension::None => "none",
        _ => "another",
    };
    assert_eq!(name, "js");
}

#[test]
fn a_match_over_the_stub_parameters_needs_a_wildcard_arm() {
    let parameters: StubParameters = "lang=python".parse().expect("python needs no parameter");
    let name = match parameters {
        StubParameters::Rust(_) => "rust",
        StubParameters::Java(_) => "java",
        StubParameters::TypeScript(_) => "ts",
        StubParameters::Python(_) => "python",
        _ => "another",
    };
    assert_eq!(name, "python");
}
