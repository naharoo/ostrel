//! Where the fixture executables of each language are, and whether this machine asked for the matrix at all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::polyglot::language::{Language, Role, fixture_variable};

/// Where a port's gate builds its fixtures, under the root of the repository.
const FIXTURES_OF_A_PORT: &str = "fixtures";

/// The variable that asks for the matrix on a machine that runs no continuous integration.
pub const OPT_IN_VARIABLE: &str = "OSTREL_E2E_POLYGLOT";

/// The variable a continuous integration runner sets.
pub const CI_VARIABLE: &str = "CI";

/// Where the gate of `language` builds its `role` fixture, under `root`: a port's fixtures are found there
/// whether or not a variable names them, so that a port that builds them cannot stay out of the matrix.
/// Rust has no such tree, and its fixtures are the binaries the suite builds beside itself.
pub fn canonical_fixture_path(root: &Path, language: Language, role: Role) -> PathBuf {
    fixture_tree_path(root, language).join(role.slug())
}

/// Where a port keeps the matrix fixtures of its SDK, under `root`: the sources it commits and the
/// executables its gate builds from them.
pub fn fixture_tree_path(root: &Path, language: Language) -> PathBuf {
    sdk_tree_path(root, language).join(FIXTURES_OF_A_PORT)
}

/// Where the SDK of `language` lives, under `root`.
pub fn sdk_tree_path(root: &Path, language: Language) -> PathBuf {
    root.join("sdks").join(language.slug())
}

/// The root of this repository, read from where this crate is.
pub fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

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

/// The fixture of every language and role: each is a path, which is a file or is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixtures {
    rust: ByRole,
    java: ByRole,
    typescript: ByRole,
    python: ByRole,
}

/// Where the two fixtures of one language are.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ByRole {
    caller: Located,
    responder: Located,
}

impl Fixtures {
    /// Where every fixture is: what a variable names, else what Rust's build left behind or the canonical
    /// path of a port's gate under `root`, each classified by `is_a_file`. A variable set to nothing names no
    /// fixture. Every participant is located, so a participant that has nothing is a path that is no file,
    /// which names what to build.
    pub fn named_in(
        variables: &BTreeMap<String, String>,
        rust: &RustFixtures,
        root: &Path,
        is_a_file: &dyn Fn(&Path) -> bool,
    ) -> Self {
        let locate = |language: Language, role: Role| {
            let named = variables
                .get(&fixture_variable(language, role))
                .filter(|value| !value.is_empty())
                .map(PathBuf::from);
            let built = match (language, role) {
                (Language::Rust, Role::Caller) => rust.caller.clone(),
                (Language::Rust, Role::Responder) => rust.responder.clone(),
                (ported, role) => canonical_fixture_path(root, ported, role),
            };
            let path = named.unwrap_or(built);
            if is_a_file(&path) {
                Located::At(path)
            } else {
                Located::NotAFile(path)
            }
        };
        let by_role = |language| ByRole {
            caller: locate(language, Role::Caller),
            responder: locate(language, Role::Responder),
        };
        Self {
            rust: by_role(Language::Rust),
            java: by_role(Language::Java),
            typescript: by_role(Language::TypeScript),
            python: by_role(Language::Python),
        }
    }

    /// The fixtures this process's environment names, read from the file system.
    pub fn of_the_process(rust: &RustFixtures) -> Self {
        Self::named_in(
            &std::env::vars().collect(),
            rust,
            &repository_root(),
            &|path| path.is_file(),
        )
    }

    /// Every fixture at the path it would be built at, and none of them built.
    pub fn nothing_built(root: &Path, rust: &RustFixtures) -> Self {
        Self::named_in(&BTreeMap::new(), rust, root, &|_nothing| false)
    }

    /// These fixtures, with the one of `language` in `role` built at `path`.
    #[must_use]
    pub fn with(mut self, language: Language, role: Role, path: impl Into<PathBuf>) -> Self {
        *self.slot(language, role) = Located::At(path.into());
        self
    }

    /// Where the fixture of `language` in `role` was looked for, and what was there.
    pub fn located(&self, language: Language, role: Role) -> &Located {
        let by_role = match language {
            Language::Rust => &self.rust,
            Language::Java => &self.java,
            Language::TypeScript => &self.typescript,
            Language::Python => &self.python,
        };
        match role {
            Role::Caller => &by_role.caller,
            Role::Responder => &by_role.responder,
        }
    }

    fn slot(&mut self, language: Language, role: Role) -> &mut Located {
        let by_role = match language {
            Language::Rust => &mut self.rust,
            Language::Java => &mut self.java,
            Language::TypeScript => &mut self.typescript,
            Language::Python => &mut self.python,
        };
        match role {
            Role::Caller => &mut by_role.caller,
            Role::Responder => &mut by_role.responder,
        }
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
