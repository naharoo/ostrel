//! The labels a responder instance declares about itself, checked against the bounds a node holds it to.

use std::collections::{BTreeMap, HashMap};

/// The most instance labels a responder instance may declare.
pub const MAX_INSTANCE_LABELS: usize = 16;
/// The longest instance label, name and value together, in bytes.
pub const MAX_INSTANCE_LABEL_BYTES: usize = 256;

/// The labels (`version`, `zone`, `pod`, …) a responder instance declares in a `Register`. The node checks the
/// same bounds, so a label this refuses is one the node would have refused that `Register` for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceLabels(BTreeMap<String, String>);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InstanceLabelsError {
    #[error(
        "a responder instance declares {count} labels, more than the {MAX_INSTANCE_LABELS} allowed"
    )]
    TooMany { count: usize },
    #[error("an instance label has no name")]
    EmptyName,
    #[error(
        "the instance label `{name}` is {bytes} bytes long, longer than the {MAX_INSTANCE_LABEL_BYTES} allowed"
    )]
    TooLong { name: String, bytes: usize },
    #[error("the instance label `{name}` is declared twice")]
    DeclaredTwice { name: String },
}

impl InstanceLabels {
    pub fn declared(labels: Vec<(String, String)>) -> Result<Self, InstanceLabelsError> {
        if labels.len() > MAX_INSTANCE_LABELS {
            return Err(InstanceLabelsError::TooMany {
                count: labels.len(),
            });
        }
        let mut declared = BTreeMap::new();
        for (name, value) in labels {
            if name.is_empty() {
                return Err(InstanceLabelsError::EmptyName);
            }
            let bytes = name.len() + value.len();
            if bytes > MAX_INSTANCE_LABEL_BYTES {
                return Err(InstanceLabelsError::TooLong { name, bytes });
            }
            if declared.insert(name.clone(), value).is_some() {
                return Err(InstanceLabelsError::DeclaredTwice { name });
            }
        }
        Ok(Self(declared))
    }

    pub fn as_map(&self) -> &BTreeMap<String, String> {
        &self.0
    }

    pub(crate) fn to_wire(&self) -> HashMap<String, String> {
        self.0.clone().into_iter().collect()
    }
}

#[cfg(test)]
#[path = "labels_test.rs"]
mod labels_test;
