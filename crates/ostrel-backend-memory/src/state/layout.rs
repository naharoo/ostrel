use ostrel_backend::{BackendError, LAYOUT_VERSION};

/// The only layout the in-memory Backend has. It keeps nothing across restarts, so there is nothing to migrate
/// from: migrating writes the version and nothing else.
const SUPPORTED_LAYOUT: u32 = LAYOUT_VERSION;

/// The layout version written by `migrate`.
#[derive(Debug, Default)]
pub(crate) struct LayoutState {
    version: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LayoutError {
    #[error("the memory backend supports layout {SUPPORTED_LAYOUT} only, not {requested}")]
    Unsupported { requested: u32 },
}

impl From<LayoutError> for BackendError {
    fn from(error: LayoutError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

impl LayoutState {
    pub(crate) fn version(&self) -> Option<u32> {
        self.version
    }

    pub(crate) fn migrate(&mut self, to: u32) -> Result<(), LayoutError> {
        if to != SUPPORTED_LAYOUT {
            return Err(LayoutError::Unsupported { requested: to });
        }
        self.version = Some(to);
        Ok(())
    }
}

#[cfg(test)]
#[path = "layout_test.rs"]
mod layout_test;
