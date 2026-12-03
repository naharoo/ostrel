//! Gateway configuration schema, loading and structural validation.
//!
//! [`load_cluster_config`] reads the cluster config file into a [`ClusterConfig`] with every default
//! applied. Secrets appear only as [`SecretRef`]s; [`SecretRef::resolve`] reads them through a
//! [`SecretSource`].

mod byte_size;
mod cel_expression;
mod host_port;
mod load;
mod schema;
mod secret;
#[cfg(test)]
mod test_support;
mod yaml;

pub use byte_size::{ByteSize, ByteSizeError};
pub use cel_expression::CelExpression;
pub use host_port::{HostPort, HostPortError};
pub use load::{LoadError, load_cluster_config};
pub use schema::*;
pub use secret::{
    ProcessSecretSource, SecretRef, SecretReferenceError, SecretResolutionError, SecretSource,
    SecretValue,
};
pub use yaml::{Location, ParseError};
