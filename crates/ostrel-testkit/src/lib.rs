//! Test utilities shared across the workspace.

pub mod billing_contract;
pub mod broadcast_contract;
pub mod call_log;
#[cfg(feature = "collector")]
pub mod collector;
pub mod drive;
pub mod example_contract;
#[cfg(feature = "kms")]
pub mod fake_kms;
pub mod forms_contract;
#[cfg(test)]
#[cfg(feature = "kms")]
mod kms_lifecycle_test;
#[cfg(test)]
#[cfg(feature = "kms")]
mod kms_provider_test;
#[cfg(feature = "node")]
pub mod node;
#[cfg(feature = "oidc")]
pub mod oidc;
pub mod passport_contract;
pub mod shipping_contract;
pub mod stall;
#[cfg(all(test, feature = "node"))]
mod stream_test;
#[cfg(all(test, feature = "node"))]
mod tapped_backend;
