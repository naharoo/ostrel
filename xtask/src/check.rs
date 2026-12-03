use std::collections::BTreeSet;
use std::fmt;

use crate::crate_name::CrateName;
use crate::glob::Glob;
use crate::rules::{CrateRules, RULES_FILE, Rules};
use crate::workspace::{Dependency, DependencyKind, Origin, Workspace};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Violation {
    UnlistedPackage(CrateName),
    MissingPackage(CrateName),
    ForbiddenInternal {
        from: CrateName,
        to: CrateName,
        kind: DependencyKind,
    },
    ForbiddenExternal {
        from: CrateName,
        to: CrateName,
        kind: DependencyKind,
        glob: Glob,
    },
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnlistedPackage(name) => {
                write!(f, "{name}: workspace package is not listed in {RULES_FILE}")
            }
            Self::MissingPackage(name) => {
                write!(
                    f,
                    "{name}: listed in {RULES_FILE} but not a workspace package"
                )
            }
            Self::ForbiddenInternal { from, to, kind } => {
                let lists = match kind {
                    DependencyKind::Normal | DependencyKind::Build => "may_depend_on",
                    DependencyKind::Dev => "may_depend_on or dev_may_depend_on",
                };
                write!(f, "{from} → {to} ({kind}): not in {lists}")
            }
            Self::ForbiddenExternal {
                from,
                to,
                kind,
                glob,
            } => write!(
                f,
                "{from} → {to} ({kind}): matches forbidden_external \"{glob}\" and is not in allowed_external_exceptions"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Report {
    checked: usize,
    violations: Vec<Violation>,
}

impl Report {
    pub(crate) fn is_ok(&self) -> bool {
        self.violations.is_empty()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.violations.len() {
            0 => write!(f, "architecture: OK ({} crates checked)", self.checked),
            count => {
                for violation in &self.violations {
                    writeln!(f, "{violation}")?;
                }
                let noun = if count == 1 {
                    "violation"
                } else {
                    "violations"
                };
                write!(f, "architecture: {count} {noun}")
            }
        }
    }
}

pub(crate) fn check(rules: &Rules, workspace: &Workspace) -> Report {
    let mut checked = 0;
    let mut violations = BTreeSet::new();
    for package in workspace.packages() {
        let Some(crate_rules) = rules.crate_rules(&package.name) else {
            violations.insert(Violation::UnlistedPackage(package.name.clone()));
            continue;
        };
        checked += 1;
        violations.extend(
            package.dependencies.iter().filter_map(|dependency| {
                dependency_violation(&package.name, crate_rules, dependency)
            }),
        );
    }
    violations.extend(
        rules
            .crate_names()
            .filter(|name| workspace.package(name).is_none())
            .map(|name| Violation::MissingPackage(name.clone())),
    );
    Report {
        checked,
        violations: violations.into_iter().collect(),
    }
}

fn dependency_violation(
    from: &CrateName,
    rules: &CrateRules,
    dependency: &Dependency,
) -> Option<Violation> {
    match (dependency.origin, dependency.kind) {
        (Origin::Workspace, kind) => {
            (!rules.allows_internal(&dependency.name, kind)).then(|| Violation::ForbiddenInternal {
                from: from.clone(),
                to: dependency.name.clone(),
                kind,
            })
        }
        (Origin::External, DependencyKind::Dev) => None,
        (Origin::External, kind @ (DependencyKind::Normal | DependencyKind::Build)) => rules
            .forbidding_glob(&dependency.name)
            .map(|glob| Violation::ForbiddenExternal {
                from: from.clone(),
                to: dependency.name.clone(),
                kind,
                glob: glob.clone(),
            }),
    }
}

#[cfg(test)]
#[path = "check_test.rs"]
mod check_test;
