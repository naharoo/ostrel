//! Gateway configuration schema, loading and structural validation.
//!
//! [`load_cluster_config`] reads the cluster config file into a [`ClusterConfig`] with every default
//! applied and checks it with [`ClusterConfig::validate`], which reports every structural violation
//! at once. Secrets appear only as [`SecretRef`]s; [`SecretRef::resolve`] reads them through a
//! [`SecretSource`].

#[macro_use]
mod config_enum;

mod byte_size;
mod canonical;
mod cel_expression;
mod cidr;
mod duration;
mod host_port;
mod inert;
mod key_prefix;
mod load;
mod never_logged;
mod op_glob;
mod parsed;
mod proto_enum;
mod schema;
mod secret;
#[cfg(test)]
mod test_support;
mod validation;
mod yaml;

pub use byte_size::{ByteSize, ByteSizeError};
pub use canonical::{CanonicalConfig, CanonicalConfigError, digest_of};
pub use cel_expression::CelExpression;
pub use cidr::{Cidr, CidrError};
pub use duration::{ConfigDuration, DurationError, format_duration, parse_duration};
pub use host_port::{HostPort, HostPortError};
pub use inert::inert_sections_set;
pub use key_prefix::{KeyPrefix, KeyPrefixError};
pub use load::{LoadError, load_cluster_config};
pub use never_logged::is_never_logged;
pub use op_glob::{OpGlob, OpGlobError};
pub use schema::*;
pub use secret::{
    SecretRef, SecretReferenceError, SecretResolutionError, SecretSource, SecretValue,
};
pub use validation::{
    Condition, ConfigViolations, MAX_POSTGRES_LISTEN_CONNECTIONS, MAX_TOKEN_BURST,
    MAX_TOKEN_BURST_SECONDS, MAX_TOKEN_CACHE_CAPACITY, MAX_TOKEN_RATE_PER_SECOND,
    OPERATOR_BY_PREFIX, SEALED_PAYLOAD_OVERHEAD_BYTES, UserTokens, Violation, ViolationKind,
    least_message_bytes, redirect_path_is_servable, token_limit_violations,
};
pub use yaml::{Location, ParseError};
