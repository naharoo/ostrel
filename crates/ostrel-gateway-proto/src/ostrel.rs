//! Types generated from the protos packaged in this crate, in modules mirroring the protobuf packages: the
//! `ostrel` package (contract options) here and `ostrel.gateway.v1` in [`gateway::v1`].

#![expect(
    clippy::doc_markdown,
    reason = "prost-build writes the docs of generated items"
)]

include!(concat!(env!("OUT_DIR"), "/ostrel.rs"));

/// The `ostrel.gateway.v1` package: the Gateway service served by gRPC listeners.
pub mod gateway {
    /// Version 1 of the Gateway protocol.
    #[expect(
        unused_qualifications,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason,
        clippy::clone_on_ref_ptr,
        clippy::default_trait_access,
        clippy::large_enum_variant,
        clippy::too_many_lines,
        reason = "tonic-prost-build generates this module, including its own `#[allow]`s"
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/ostrel.gateway.v1.rs"));
    }
}

/// The encoded `FileDescriptorSet` of the options and gateway protos, with their imports and source info.
pub const FILE_DESCRIPTOR_SET: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ostrel.fds.bin"));

#[cfg(test)]
#[path = "ostrel_test.rs"]
mod ostrel_test;
