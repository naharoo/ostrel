use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::crate_name::CrateName;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DependencyKind {
    Normal,
    Build,
    Dev,
}

impl fmt::Display for DependencyKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Normal => "normal",
            Self::Build => "build",
            Self::Dev => "dev",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Origin {
    Workspace,
    External,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Dependency {
    pub(crate) name: CrateName,
    pub(crate) kind: DependencyKind,
    pub(crate) origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Package {
    pub(crate) name: CrateName,
    pub(crate) dependencies: BTreeSet<Dependency>,
}

/// The workspace packages and their direct dependencies, as reported by
/// `cargo metadata --format-version 1 --no-deps`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Workspace {
    root: PathBuf,
    packages: BTreeMap<CrateName, Package>,
}

impl Workspace {
    pub(crate) fn from_metadata_json(json: &str) -> Result<Self, MetadataError> {
        let raw: RawMetadata = serde_json::from_str(json).map_err(MetadataError)?;
        let members: BTreeSet<&CrateName> =
            raw.packages.iter().map(|package| &package.name).collect();
        let packages = raw
            .packages
            .iter()
            .map(|package| {
                let dependencies = package
                    .dependencies
                    .iter()
                    .map(|dependency| Dependency {
                        name: dependency.name.clone(),
                        kind: dependency
                            .kind
                            .map_or(DependencyKind::Normal, DependencyKind::from),
                        origin: if members.contains(&dependency.name) {
                            Origin::Workspace
                        } else {
                            Origin::External
                        },
                    })
                    .collect();
                let package = Package {
                    name: package.name.clone(),
                    dependencies,
                };
                (package.name.clone(), package)
            })
            .collect();
        Ok(Self {
            root: raw.workspace_root,
            packages,
        })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn package(&self, name: &CrateName) -> Option<&Package> {
        self.packages.get(name)
    }

    pub(crate) fn packages(&self) -> impl Iterator<Item = &Package> {
        self.packages.values()
    }
}

#[derive(Debug)]
pub(crate) struct MetadataError(serde_json::Error);

impl fmt::Display for MetadataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot read cargo metadata output: {}", self.0)
    }
}

impl Error for MetadataError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

#[derive(Deserialize)]
struct RawMetadata {
    workspace_root: PathBuf,
    packages: Vec<RawPackage>,
}

#[derive(Deserialize)]
struct RawPackage {
    name: CrateName,
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize)]
struct RawDependency {
    name: CrateName,
    kind: Option<RawKind>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RawKind {
    Build,
    Dev,
}

impl From<RawKind> for DependencyKind {
    fn from(kind: RawKind) -> Self {
        match kind {
            RawKind::Build => Self::Build,
            RawKind::Dev => Self::Dev,
        }
    }
}

#[cfg(test)]
#[path = "workspace_test.rs"]
mod workspace_test;
