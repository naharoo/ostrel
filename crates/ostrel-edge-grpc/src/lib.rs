//! The gRPC listener that serves the gateway service.

pub mod gateway;

#[cfg(test)]
pub(crate) mod oauth {
    pub(crate) mod test_support;
}
