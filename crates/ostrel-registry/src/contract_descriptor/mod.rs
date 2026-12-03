//! What the registry reads from a contract's descriptors, shared by its checks: element paths, exchange
//! patterns and the Ostrel options of services and rpcs.

mod element_path;
mod exchange_pattern;
mod ostrel_options;

#[cfg(test)]
pub(crate) mod test_support;

pub use element_path::ElementPath;
pub use exchange_pattern::exchange_pattern;
pub(crate) use ostrel_options::{
    OP_OPTION, SERVICE_DEFAULTS_OPTION, read_op_options, read_service_defaults,
    unknown_op_option_fields, unknown_service_default_fields,
};
