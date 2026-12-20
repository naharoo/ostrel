# ostrel-gateway-proto

The wire protocol of [Ostrel](https://github.com/naharoo/ostrel), an RPC gateway, as a Rust crate: the protobuf
definitions of the `ostrel.gateway.v1` Gateway service and of the `ostrel` contract options (`(ostrel.op)` and
`(ostrel.service_defaults)`), their generated types, and the canonical form and content hash of a contract's
descriptors.

Most users depend on [`ostrel-sdk`](https://crates.io/crates/ostrel-sdk), which re-exports what a caller or a
responder needs. This crate is for what speaks the protocol or writes contracts without an SDK, such as another
language's stub generator.

The `.proto` files are in this crate's `proto/` directory, so a build from the registry sees the files the
repository does.

Licensed under the Apache License 2.0.
