//! The names of the containers the harness starts. A container started without a name gets one from Docker's
//! generator, and a generated name whose network endpoint a container removed a moment before has not yet
//! released makes the start fail; a name that ends in a fresh uuid is never given twice, whatever process namespace or Docker client asked for it.

/// A name for a container that serves `role`, unique across every process that shares the Docker daemon.
pub fn unique(role: &str) -> String {
    format!("ostrel-e2e-{role}-{}", uuid::Uuid::now_v7().simple())
}

#[cfg(test)]
#[path = "container_name_test.rs"]
mod container_name_test;
