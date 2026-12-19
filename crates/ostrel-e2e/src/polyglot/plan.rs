//! What the matrix does with one pair of languages: run it, report it as not yet ported, skip it, or fail.

use std::fmt;
use std::path::PathBuf;

use crate::polyglot::fixtures::{Demand, Fixtures, Located, OPT_IN_VARIABLE, RustFixtures};
use crate::polyglot::language::{Language, Role, fixture_variable};
use crate::polyglot::register::Register;

/// The matrix as this machine can run it.
#[derive(Debug, Clone)]
pub struct Matrix {
    demand: Demand,
    fixtures: Fixtures,
    register: Register,
}

impl Matrix {
    pub fn new(demand: Demand, fixtures: Fixtures, register: Register) -> Self {
        Self {
            demand,
            fixtures,
            register,
        }
    }

    /// The matrix of this machine: what its environment asks for, the fixtures its environment names, and the
    /// register of this repository.
    pub fn of_the_process(rust: &RustFixtures) -> Self {
        Self::new(
            Demand::of_the_process(),
            Fixtures::of_the_process(rust),
            Register::OF_THE_MATRIX,
        )
    }

    /// What is to be done with the cell of `caller` calling `responder`.
    pub fn plan(&self, caller: Language, responder: Language) -> Result<Plan, PlanError> {
        if !self.demand.wanted() {
            return Ok(Plan::Skipped(Skip { caller, responder }));
        }
        let by_the_caller = self.side(caller, Role::Caller)?;
        let by_the_responder = self.side(responder, Role::Responder)?;
        match (by_the_caller, by_the_responder) {
            (Side::Fixture(caller_fixture), Side::Fixture(responder_fixture)) => {
                Ok(Plan::Run(Participants {
                    caller,
                    responder,
                    caller_fixture,
                    responder_fixture,
                }))
            }
            (by_the_caller, by_the_responder) => Ok(Plan::NotYetPorted(Gap {
                caller,
                responder,
                missing: gaps([(caller, by_the_caller), (responder, by_the_responder)]),
            })),
        }
    }

    /// What one side of a cell is: its fixture, or the register's reason for it having none. A fixture that
    /// is missing where the register records nothing, and a fixture that exists where the register records a
    /// gap, are both failures.
    fn side(&self, language: Language, role: Role) -> Result<Side, PlanError> {
        let recorded = self.register.gap(language);
        match (recorded, self.fixtures.located(language, role)) {
            (Some(_reason), Some(Located::At(path))) => Err(PlanError::StaleGap {
                language,
                role,
                path: path.clone(),
            }),
            (Some(reason), Some(Located::NotAFile(..)) | None) => Ok(Side::Gap(reason)),
            (None, Some(Located::At(path))) => Ok(Side::Fixture(path.clone())),
            (None, Some(Located::NotAFile(path))) => Err(PlanError::NoSuchFixture {
                language,
                role,
                variable: fixture_variable(language, role),
                path: path.clone(),
            }),
            (None, None) => Err(PlanError::MissingFixture {
                language,
                role,
                variable: fixture_variable(language, role),
            }),
        }
    }
}

enum Side {
    Fixture(PathBuf),
    Gap(&'static str),
}

/// The languages of the two sides that have no fixtures, each named once.
fn gaps(sides: [(Language, Side); 2]) -> Vec<(Language, &'static str)> {
    let mut missing: Vec<(Language, &'static str)> = Vec::new();
    for (language, side) in sides {
        let Side::Gap(reason) = side else {
            continue;
        };
        if !missing.iter().any(|(recorded, _why)| *recorded == language) {
            missing.push((language, reason));
        }
    }
    missing
}

/// What is to be done with one cell of the matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Run(Participants),
    NotYetPorted(Gap),
    Skipped(Skip),
}

/// The two fixtures of a cell that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Participants {
    pub caller: Language,
    pub responder: Language,
    pub caller_fixture: PathBuf,
    pub responder_fixture: PathBuf,
}

/// A cell no port serves yet, and the register's reason for each side that is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub caller: Language,
    pub responder: Language,
    pub missing: Vec<(Language, &'static str)>,
}

impl fmt::Display for Gap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let missing: Vec<String> = self
            .missing
            .iter()
            .map(|(language, reason)| format!("{language}: {reason}"))
            .collect();
        write!(
            formatter,
            "{} -> {}: not yet in the matrix: {}",
            self.caller,
            self.responder,
            missing.join("; ")
        )
    }
}

/// A cell this machine was not asked to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skip {
    pub caller: Language,
    pub responder: Language,
}

impl fmt::Display for Skip {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} -> {}: skipped, set {OPT_IN_VARIABLE}=1 to run the cross-language matrix",
            self.caller, self.responder
        )
    }
}

/// Why a cell could not be planned at all, which fails the matrix instead of shrinking it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    #[error("the {role} fixture of {language} is missing: build it and name it in {variable}")]
    MissingFixture {
        language: Language,
        role: Role,
        variable: String,
    },
    #[error("the {role} fixture of {language}, named in {variable}, is no file: {}", path.display())]
    NoSuchFixture {
        language: Language,
        role: Role,
        variable: String,
        path: PathBuf,
    },
    #[error(
        "{language} is recorded as not yet in the matrix, but its {role} fixture exists: {}; delete its row from the register",
        path.display()
    )]
    StaleGap {
        language: Language,
        role: Role,
        path: PathBuf,
    },
}

#[cfg(test)]
#[path = "plan_test.rs"]
mod plan_test;
