//! The names of the containers the Redis tests start, shared by the unit tests and the integration tests. A
//! container started without a name gets one from Docker's generator, and a generated name whose network endpoint
//! a container removed a moment before has not yet released makes the start fail; a name that ends in a fresh uuid is
//! never given twice, whatever process namespace or Docker client asked for it.

/// A name for a container that serves `role`, unique across every process that shares the Docker daemon.
pub(crate) fn unique(role: &str) -> String {
    format!(
        "ostrel-redis-tests-{role}-{}",
        uuid::Uuid::now_v7().simple()
    )
}
