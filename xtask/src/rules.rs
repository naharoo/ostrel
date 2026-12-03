use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use serde::Deserialize;

use crate::crate_name::CrateName;
use crate::glob::Glob;
use crate::workspace::DependencyKind;

pub(crate) const RULES_FILE: &str = "docs/architecture/dependency-rules.toml";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(transparent)]
pub(crate) struct LayerName(String);

impl fmt::Display for LayerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The parsed and validated dependency rules file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rules {
    crates: BTreeMap<CrateName, CrateRules>,
}

/// One crate's rules, with its layer's `forbidden_external` already merged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CrateRules {
    may_depend_on: BTreeSet<CrateName>,
    dev_may_depend_on: BTreeSet<CrateName>,
    forbidden_external: Vec<Glob>,
    allowed_external_exceptions: Vec<Glob>,
}

impl Rules {
    pub(crate) fn parse(text: &str) -> Result<Self, RulesError> {
        let raw: RawRules = toml::from_str(text).map_err(RulesError::Parse)?;
        if let Some(layer) = raw
            .layers
            .iter()
            .find_map(|(name, layer)| layer.description.trim().is_empty().then_some(name))
        {
            return Err(RulesError::EmptyDescription {
                layer: layer.clone(),
            });
        }
        let crates = raw
            .crates
            .iter()
            .map(|(name, entry)| Ok((name.clone(), CrateRules::resolve(name, entry, &raw)?)))
            .collect::<Result<_, RulesError>>()?;
        Ok(Self { crates })
    }

    pub(crate) fn crate_rules(&self, name: &CrateName) -> Option<&CrateRules> {
        self.crates.get(name)
    }

    pub(crate) fn crate_names(&self) -> impl Iterator<Item = &CrateName> {
        self.crates.keys()
    }
}

impl CrateRules {
    fn resolve(name: &CrateName, entry: &RawCrate, raw: &RawRules) -> Result<Self, RulesError> {
        let layer = raw
            .layers
            .get(&entry.layer)
            .ok_or_else(|| RulesError::UnknownLayer {
                crate_name: name.clone(),
                layer: entry.layer.clone(),
            })?;
        for (field, references) in [
            ("may_depend_on", &entry.may_depend_on),
            ("dev_may_depend_on", &entry.dev_may_depend_on),
        ] {
            if let Some(reference) = references
                .iter()
                .find(|reference| !raw.crates.contains_key(*reference))
            {
                return Err(RulesError::UnknownCrate {
                    crate_name: name.clone(),
                    field,
                    reference: reference.clone(),
                });
            }
        }
        Ok(Self {
            may_depend_on: entry.may_depend_on.clone(),
            dev_may_depend_on: entry.dev_may_depend_on.clone(),
            forbidden_external: layer
                .forbidden_external
                .iter()
                .chain(&entry.forbidden_external)
                .cloned()
                .collect(),
            allowed_external_exceptions: entry.allowed_external_exceptions.clone(),
        })
    }

    pub(crate) fn allows_internal(&self, dependency: &CrateName, kind: DependencyKind) -> bool {
        match kind {
            DependencyKind::Normal | DependencyKind::Build => {
                self.may_depend_on.contains(dependency)
            }
            DependencyKind::Dev => {
                self.may_depend_on.contains(dependency)
                    || self.dev_may_depend_on.contains(dependency)
            }
        }
    }

    /// The first `forbidden_external` glob that bans `dependency`, unless an exception allows it.
    pub(crate) fn forbidding_glob(&self, dependency: &CrateName) -> Option<&Glob> {
        let name = dependency.as_str();
        if self
            .allowed_external_exceptions
            .iter()
            .any(|glob| glob.matches(name))
        {
            return None;
        }
        self.forbidden_external
            .iter()
            .find(|glob| glob.matches(name))
    }
}

#[derive(Debug)]
pub(crate) enum RulesError {
    Parse(toml::de::Error),
    EmptyDescription {
        layer: LayerName,
    },
    UnknownLayer {
        crate_name: CrateName,
        layer: LayerName,
    },
    UnknownCrate {
        crate_name: CrateName,
        field: &'static str,
        reference: CrateName,
    },
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(f, "malformed dependency rules: {error}"),
            Self::EmptyDescription { layer } => {
                write!(f, "layer {layer} needs a non-empty description")
            }
            Self::UnknownLayer { crate_name, layer } => {
                write!(f, "crate {crate_name} refers to unknown layer {layer}")
            }
            Self::UnknownCrate {
                crate_name,
                field,
                reference,
            } => write!(
                f,
                "crate {crate_name} lists {reference} in {field}, but {reference} has no [crates.{reference}] entry"
            ),
        }
    }
}

impl Error for RulesError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Parse(error) => Some(error),
            Self::EmptyDescription { .. }
            | Self::UnknownLayer { .. }
            | Self::UnknownCrate { .. } => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRules {
    layers: BTreeMap<LayerName, RawLayer>,
    crates: BTreeMap<CrateName, RawCrate>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLayer {
    description: String,
    #[serde(default)]
    forbidden_external: Vec<Glob>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCrate {
    layer: LayerName,
    #[serde(default)]
    may_depend_on: BTreeSet<CrateName>,
    #[serde(default)]
    dev_may_depend_on: BTreeSet<CrateName>,
    #[serde(default)]
    forbidden_external: Vec<Glob>,
    #[serde(default)]
    allowed_external_exceptions: Vec<Glob>,
}

#[cfg(test)]
#[path = "rules_test.rs"]
mod rules_test;
