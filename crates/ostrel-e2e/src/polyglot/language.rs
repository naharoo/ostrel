//! The languages the matrix pairs, and the two roles each of them plays.

use std::fmt;

/// A language of the matrix: every one of them is paired with every other, as the caller and as the responder
/// of a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Language {
    Rust,
    Java,
    TypeScript,
    Python,
}

impl Language {
    pub const ALL: [Self; 4] = [Self::Rust, Self::Java, Self::TypeScript, Self::Python];

    /// The `ostrel-sdk` name the SDK of this language sends, which its responder fixture writes into every
    /// answer, so that a cell served by another runtime is seen.
    pub fn sdk_name(self) -> &'static str {
        match self {
            Self::Rust => ostrel_sdk::SDK_NAME,
            Self::Java => "ostrel-java",
            Self::TypeScript => "ostrel-ts",
            Self::Python => "ostrel-python",
        }
    }

    /// The language as people write it, which a sentence about it uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Java => "Java",
            Self::TypeScript => "TypeScript",
            Self::Python => "Python",
        }
    }

    /// The word that names the language in a test name, in a variable and in a verdict.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Java => "java",
            Self::TypeScript => "ts",
            Self::Python => "python",
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.slug())
    }
}

/// The part a participant plays in a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Caller,
    Responder,
}

impl Role {
    pub const ALL: [Self; 2] = [Self::Caller, Self::Responder];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Caller => "caller",
            Self::Responder => "responder",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.slug())
    }
}

/// The variable that names the executable of the fixture of `language` in `role`.
pub fn fixture_variable(language: Language, role: Role) -> String {
    format!(
        "OSTREL_POLYGLOT_{}_{}",
        language.slug().to_uppercase(),
        role.slug().to_uppercase()
    )
}

#[cfg(test)]
#[path = "language_test.rs"]
mod language_test;
