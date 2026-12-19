//! One file of the plugin's response, whichever language it is written in.

/// The versions of the runtime a stub is generated for: this release and every later one that cannot
/// change the gateway protocol, which semver's caret already means.
pub(crate) const REQUIRED_RUNTIME: &str = concat!("^", env!("CARGO_PKG_VERSION"));

/// One file of the plugin's response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedFile {
    name: String,
    content: String,
}

impl GeneratedFile {
    pub(crate) fn new(name: String, content: String) -> Self {
        Self { name, content }
    }

    /// The path of the file, relative to the output directory `protoc` was given.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn content(&self) -> &str {
        &self.content
    }
}
