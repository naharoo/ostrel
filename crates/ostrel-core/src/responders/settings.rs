//! The responder settings a Session carries, each parsed once against the bound that caps it.

use std::collections::BTreeMap;

use ostrel_config::CapsConfig;

/// The most instance labels a responder instance may carry.
pub const MAX_INSTANCE_LABELS: usize = 16;
/// The longest instance label, name and value together, in bytes.
pub const MAX_INSTANCE_LABEL_BYTES: usize = 256;

/// How many invocations a registration's Session may hold at once, within `caps.max_capacity_per_session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CapacityError {
    #[error("a registration that can hold no invocation serves nothing")]
    Zero,
    #[error("a capacity of {capacity} is over caps.max_capacity_per_session, which is {max}")]
    OverCap { capacity: u32, max: u32 },
}

impl Capacity {
    pub fn new(capacity: u32, caps: &CapsConfig) -> Result<Self, CapacityError> {
        if capacity == 0 {
            return Err(CapacityError::Zero);
        }
        if capacity > caps.max_capacity_per_session {
            return Err(CapacityError::OverCap {
                capacity,
                max: caps.max_capacity_per_session,
            });
        }
        Ok(Self(capacity))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

/// The instance labels of a responder instance, which the UI shows and every attempt it claims keeps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceLabels(BTreeMap<String, String>);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InstanceLabelsError {
    #[error("a responder instance carries {count} labels, more than the {max} allowed")]
    TooMany { count: usize, max: usize },
    #[error("an instance label has no name")]
    EmptyName,
    #[error("instance label {name} is {bytes} bytes long, longer than the {max} allowed")]
    LabelTooLong {
        name: String,
        bytes: usize,
        max: usize,
    },
}

impl InstanceLabels {
    pub fn new(labels: BTreeMap<String, String>) -> Result<Self, InstanceLabelsError> {
        if labels.len() > MAX_INSTANCE_LABELS {
            return Err(InstanceLabelsError::TooMany {
                count: labels.len(),
                max: MAX_INSTANCE_LABELS,
            });
        }
        for (name, value) in &labels {
            if name.is_empty() {
                return Err(InstanceLabelsError::EmptyName);
            }
            let bytes = name.len() + value.len();
            if bytes > MAX_INSTANCE_LABEL_BYTES {
                return Err(InstanceLabelsError::LabelTooLong {
                    name: name.clone(),
                    bytes,
                    max: MAX_INSTANCE_LABEL_BYTES,
                });
            }
        }
        Ok(Self(labels))
    }

    /// The labels of one registration: those of its Session's `Hello`, each one a registration declares itself
    /// replaced by its own value, within the bounds an instance is held to.
    pub fn of_registration(
        session: &Self,
        own: Option<&BTreeMap<String, String>>,
    ) -> Result<Self, InstanceLabelsError> {
        let mut labels = session.0.clone();
        labels.extend(
            own.into_iter()
                .flatten()
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        Self::new(labels)
    }

    pub fn as_map(&self) -> &BTreeMap<String, String> {
        &self.0
    }
}

#[cfg(test)]
#[path = "settings_test.rs"]
mod settings_test;
