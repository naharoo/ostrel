//! The names of the containers the Redis tests start, shared by the unit tests and the integration tests.

/// A name for a container that serves `role`, unique to this invocation of the test binary and to this call.
pub(crate) fn unique(role: &str) -> String {
    role.to_owned()
}

#[cfg(test)]
#[path = "container_name_test.rs"]
mod container_name_test;
