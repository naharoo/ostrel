//! One file of the plugin's response, whichever language it is written in.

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
