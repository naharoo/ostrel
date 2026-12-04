//! The Gateway service as callers use it: `Invoke`, `Attach`, `Cancel` and `GetCall`.

mod accepted_call;
mod attach;
mod invoke;

pub mod authentication;
pub mod call_status;
pub mod drain;
pub mod frame_stream;
pub mod frames;
pub mod status;
pub mod use_cases;

#[cfg(test)]
mod test_support;
