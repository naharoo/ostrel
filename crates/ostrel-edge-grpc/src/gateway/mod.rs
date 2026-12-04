//! The Gateway service as callers use it: `Invoke`, `Attach`, `Cancel` and `GetCall`.

pub mod authentication;
pub mod call_status;
pub mod drain;
pub mod frame_stream;
pub mod frames;
pub mod status;
pub mod use_cases;

#[cfg(test)]
mod test_support;
