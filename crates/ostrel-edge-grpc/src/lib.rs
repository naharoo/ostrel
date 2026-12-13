//! The gRPC listener that serves the gateway service.

pub mod gateway;

pub use ostrel_core::wall_clock::WallClock;

#[cfg(test)]
pub(crate) mod oauth {
    pub(crate) mod test_support;
}
