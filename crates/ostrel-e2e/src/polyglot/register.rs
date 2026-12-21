//! The register of the languages that are not in the matrix yet: the one place the matrix shrinks, and a row
//! of it is deleted by the work package that lands the port.

use crate::polyglot::language::Language;

/// What stands between each language and the matrix. A port joins the matrix by deleting its row and
/// building the two fixtures; a row left behind when the fixtures exist fails the matrix.
const GAPS: &[(Language, Cause)] = &[
    (Language::Java, Cause::FixturesUnwritten),
    (Language::TypeScript, Cause::FixturesUnwritten),
];

/// What stands between a language and the matrix. A cause is a value and not a sentence, so that the
/// repository can be read for which cause holds and a row cannot outlive its reason; the sentence a reader
/// sees is written from the cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// No SDK of this language: the port writes the SDK and the two fixtures together.
    SdkUnported,
    /// The SDK has landed and the matrix needs nothing of it that is missing.
    FixturesUnwritten,
}

impl Cause {
    /// Why the language is not in the matrix, said in a sentence of its own.
    pub fn why(self, language: Language) -> String {
        let name = language.name();
        match self {
            Self::SdkUnported => format!(
                "the {name} SDK is built by a work package of its own and has not landed, and its two matrix \
                 fixtures land with it"
            ),
            Self::FixturesUnwritten => format!(
                "the {name} SDK has landed and the matrix needs nothing of it that is missing: its two \
                 fixtures are unwritten, and writing them is the whole of the gap"
            ),
        }
    }
}

/// The languages that are not in the matrix yet, and what stands between each of them and it.
#[derive(Debug, Clone, Copy)]
pub struct Register(&'static [(Language, Cause)]);

impl Register {
    /// The register of this repository.
    pub const OF_THE_MATRIX: Self = Self(GAPS);

    pub const fn of(rows: &'static [(Language, Cause)]) -> Self {
        Self(rows)
    }

    pub fn rows(self) -> &'static [(Language, Cause)] {
        self.0
    }

    /// What stands between `language` and the matrix, if anything does.
    pub fn gap(self, language: Language) -> Option<Cause> {
        self.0
            .iter()
            .find(|(recorded, _reason)| *recorded == language)
            .map(|(_recorded, reason)| *reason)
    }
}

#[cfg(test)]
#[path = "register_test.rs"]
mod register_test;
