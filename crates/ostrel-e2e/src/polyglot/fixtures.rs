//! Where the fixture executables of each language are, and whether this machine asked for the matrix at all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::polyglot::language::{Language, Role, fixture_variable};

/// The variable that asks for the matrix on a machine that runs no continuous integration.
pub const OPT_IN_VARIABLE: &str = "OSTREL_E2E_POLYGLOT";

/// The variable a continuous integration runner sets.
pub const CI_VARIABLE: &str = "CI";

/// Where a fixture was looked for, and what was there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located {
    /// A file, which is the fixture.
    At(PathBuf),
    /// A path that is no file: a fixture that was named and not built.
    NotAFile(PathBuf),
}

/// The two fixtures of the Rust SDK, which the suite builds beside itself and hands in rather than reading
/// from a variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustFixtures {
    pub caller: PathBuf,
    pub responder: PathBuf,
}

/// The fixture of every language and role this machine has.
#[derive(Debug, Clone, Default)]
pub struct Fixtures {
    located: BTreeMap<(Language, Role), Located>,
}

impl Fixtures {
    /// No fixture at all.
    pub fn none() -> Self {
        Self::default()
    }

    /// These fixtures and one more, which is a file.
    #[must_use]
    pub fn with(mut self, language: Language, role: Role, path: impl Into<PathBuf>) -> Self {
        self.located
            .insert((language, role), Located::At(path.into()));
        self
    }

    /// These fixtures and one more, whose path is no file.
    #[must_use]
    pub fn with_a_path_that_is_no_file(
        mut self,
        language: Language,
        role: Role,
        path: impl Into<PathBuf>,
    ) -> Self {
        self.located
            .insert((language, role), Located::NotAFile(path.into()));
        self
    }

    pub fn located(&self, language: Language, role: Role) -> Option<&Located> {
        self.located.get(&(language, role))
    }

    /// The fixtures `variables` name, with Rust's two taken from the build where no variable names them, each
    /// classified by `is_a_file`. A variable set to nothing names no fixture.
    pub fn named_in(
        variables: &BTreeMap<String, String>,
        rust: &RustFixtures,
        is_a_file: &dyn Fn(&Path) -> bool,
    ) -> Self {
        let mut located = BTreeMap::new();
        for language in Language::ALL {
            for role in Role::ALL {
                let named = variables
                    .get(&fixture_variable(language, role))
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from);
                let built = match (language, role) {
                    (Language::Rust, Role::Caller) => Some(rust.caller.clone()),
                    (Language::Rust, Role::Responder) => Some(rust.responder.clone()),
                    _elsewhere => None,
                };
                let Some(path) = named.or(built) else {
                    continue;
                };
                let found = if is_a_file(&path) {
                    Located::At(path)
                } else {
                    Located::NotAFile(path)
                };
                located.insert((language, role), found);
            }
        }
        Self { located }
    }

    /// The fixtures this process's environment names, read from the file system.
    pub fn of_the_process(rust: &RustFixtures) -> Self {
        Self::named_in(&std::env::vars().collect(), rust, &|path| path.is_file())
    }
}

/// What this machine asked of the matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Demand {
    pub continuous_integration: bool,
    pub opted_in: bool,
}

impl Demand {
    /// What the two variables say; either of them set to anything asks for the matrix.
    pub fn read(continuous_integration: Option<&str>, opted_in: Option<&str>) -> Self {
        Self {
            continuous_integration: set(continuous_integration),
            opted_in: set(opted_in),
        }
    }

    pub fn of_the_process() -> Self {
        Self::read(
            std::env::var(CI_VARIABLE).ok().as_deref(),
            std::env::var(OPT_IN_VARIABLE).ok().as_deref(),
        )
    }

    /// Whether the matrix was asked for at all.
    pub fn wanted(self) -> bool {
        self.continuous_integration || self.opted_in
    }
}

fn set(value: Option<&str>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
#[path = "fixtures_test.rs"]
mod fixtures_test;
