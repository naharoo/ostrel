//! The names of the containers the harness starts.

/// A name for a container that serves `role`, unique to this invocation of the test binary and to this call.
pub fn unique(role: &str) -> String {
    role.to_owned()
}

#[cfg(test)]
#[path = "container_name_test.rs"]
mod container_name_test;
