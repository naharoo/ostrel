# 0961. The Java SDK generates its wire messages from a copy of the gateway proto without the reservation protoc refuses

- Status: Superseded by [0964](0964-the-java-runtime-follows-the-codegen-contract-where-it-and-the-first-surface-differ-and-the-gateway-proto-is-copied-as-it-is.md)
- Date: 2026-12-19

## Context

The gateway proto reserves the name `attributes` in `Identity` and also declares a field of that name. protoc 28.3 refuses that (`Field name "attributes" is reserved`); the Rust `prost` build tolerates it, so the Rust gate never noticed. The wire messages must not appear in the SDK's public API, and Java needs its own `java_package`.

## Decision

A Gradle task copies `proto/ostrel/gateway/v1/gateway.proto` into the build directory, adds `option java_package = "io.github.naharoo.ostrel.sdk.wire"` and `java_multiple_files = true`, and drops the line `reserved "attributes";`. protobuf-java then generates the wire messages into an internal package that generated stubs and callers never see. Dropping a reserved name changes no byte on the wire.

**This is a temporary workaround.** The proto is being corrected at its source; once the corrected proto lands the task stops dropping the line and this decision is amended.

## Consequences

The wire types are internal and can change with the proto without changing the public surface. Until the proto is corrected, the Java build carries one private edit of the contract, which is why it is recorded.
