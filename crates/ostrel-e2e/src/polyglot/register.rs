//! The register of the languages that are not in the matrix yet: the one place the matrix shrinks, and a row
//! of it is deleted by the work package that lands the port.

use crate::polyglot::language::Language;

/// Why each language is not in the matrix yet. A port joins the matrix by deleting its row and building the
/// two fixtures; a row left behind when the fixtures exist fails the matrix.
const GAPS: &[(Language, &str)] = &[
    (
        Language::Java,
        "the Java SDK and its matrix fixtures are built by a work package of their own and have not landed",
    ),
    (
        Language::TypeScript,
        "the TypeScript SDK and its matrix fixtures are built by a work package of their own and have not landed",
    ),
    (
        Language::Python,
        "the Python SDK and its matrix fixtures are built by a work package of their own and have not landed",
    ),
];

/// The languages that are not in the matrix yet, and why.
#[derive(Debug, Clone, Copy)]
pub struct Register(&'static [(Language, &'static str)]);

impl Register {
    /// The register of this repository.
    pub const OF_THE_MATRIX: Self = Self(GAPS);

    pub const fn of(rows: &'static [(Language, &'static str)]) -> Self {
        Self(rows)
    }

    pub fn rows(self) -> &'static [(Language, &'static str)] {
        self.0
    }

    /// Why `language` is not in the matrix yet, if it is not.
    pub fn gap(self, language: Language) -> Option<&'static str> {
        self.0
            .iter()
            .find(|(recorded, _reason)| *recorded == language)
            .map(|(_recorded, reason)| *reason)
    }
}

#[cfg(test)]
#[path = "register_test.rs"]
mod register_test;
