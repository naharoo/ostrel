# 0041. Protobuf compilation and internal records

- Status: Accepted
- Date: 2026-12-03

## Context

`ostrel-proto` owns the protobuf sources under `proto/ostrel` (spec [§4.1](../spec/04-repository-crates-build.md)): the contract options (`ostrel/options.proto`, [Appendix A.1](../spec/a-protobuf-files.md)), the Gateway protocol (`ostrel/gateway/v1/gateway.proto`, [§23.2](../spec/23-edge-grpc.md)) and the internal records (`ostrel/internal/v1/*.proto`, [Appendix A.3](../spec/a-protobuf-files.md)). Their Rust types (prost) and the Gateway service stubs (tonic) are generated at build time.

The usual route, `prost-build` and `tonic-build`, shells out to a system `protoc`. The development image and CI have none, and requiring one would make the build depend on a tool outside Cargo whose version is not pinned by `Cargo.lock`. [Appendix A](../spec/a-protobuf-files.md) also asks for `protoc`/`buf lint` in CI to keep top-level enum value names unique across the `ostrel` package.

[Appendix A.3](../spec/a-protobuf-files.md) leaves the layout of the internal records to the implementation but requires field-number discipline, because records outlive node versions during rolling upgrades.

## Decision

**Compiler.** `crates/ostrel-proto/build.rs` compiles `proto/ostrel` with `protox` (a pure-Rust protobuf compiler) into a `FileDescriptorSet` with imports and source info, and feeds it to `tonic-prost-build` (`compile_fds`), which drives `prost-build` and generates the Gateway client and server without the transport layer (`build_transport(false)`; listeners add tonic's transport features in their own crates). No system `protoc` is needed anywhere. Dependencies: `prost`, `prost-types`, `tonic` (`codegen` feature only), `tonic-prost`; build: `protox`, `tonic-prost-build`.

**Module layout.** Generated modules mirror the protobuf packages, because prost refers to other packages by relative `super::` paths: `ostrel_proto::ostrel` (package `ostrel`), `ostrel_proto::ostrel::gateway::v1` and `ostrel_proto::ostrel::internal::v1`. `ostrel_proto::ostrel::FILE_DESCRIPTOR_SET` holds the encoded descriptor set the code was generated from.

**Lints on generated code.** Generated modules carry `#[expect(…, reason)]` for exactly the workspace lints the generator's output trips (tonic's own `#[allow]`s, doc markdown, unnecessary qualifications and a few pedantic lints). `expect` fails the build when a generator upgrade makes one of them stale.

**Enum value uniqueness.** Enforced in the test suite instead of a separate `protoc`/`buf lint` step: `protox` rejects colliding names while compiling, and a test asserts that enum value names are unique within every `ostrel*` package and message scope. Both run in `just ready`, so CI checks the rule on every change.

**Internal records.** All six records live in `proto/ostrel/internal/v1/records.proto` (package `ostrel.internal.v1`), whose header states the field-number discipline once: never renumber, retype or change the cardinality of a field or enum value; add with new numbers only; delete by reserving both number and name. Conventions: durations are `uint64` milliseconds (`_ms`), instants are `int64` Unix microseconds (`_unix_us`), and enums of `ostrel` and `ostrel.gateway.v1` are reused instead of copied. `bytes` fields documented as user data hold the payload envelope when payload encryption applies, so the record layout is the same with and without encryption.

**Field-number lock.** `proto/ostrel/internal/v1/field-numbers.lock` lists every field and enum value of `ostrel.internal.v1` with its number, cardinality and type. Tests fail when a locked entry changes, when it disappears without its number and name being reserved, and when a new entry is not yet locked. The lock turns the discipline into a gate instead of a review convention.

**Record contents.** Where the spec names fields, they are used (call record [§11.7](../spec/11-call-lifecycle.md), policy snapshot [§10.2](../spec/10-op-policy.md), audit record [§28.4](../spec/28-observability.md), DEK lifecycle [§27.3](../spec/27-payload-encryption.md)). `CallRecordInit` carries what a node knows at admission; timestamps the Backend assigns (`admitted_at`, `wait_until`) are not in it, and the deadline travels separately in `NewCall`. `PolicySnapshot` mirrors `OpOptions` field numbers with every value resolved; "unlimited" and "none" are absent `optional` fields, never sentinel zeros. Custom metadata is stored as an encoded `CallMetadata` so it can be enveloped like other user data.

## Consequences

- `cargo build` works on any host with only the pinned Rust toolchain; the Docker image and CI need no protobuf tooling.
- `protox` is a second protobuf front end next to `protoc`. Differences in edge cases (for example `edition 2023` support) surface as build errors in Ostrel, not silently.
- Adding a field to an internal record takes one extra line in the lock file; the failing test prints it.
- The lock only protects `ostrel.internal.v1`. The public protos are guarded by the registry's breaking-change rules and by the spec text itself.

## Alternatives considered

- **System `protoc` via `prost-build`/`tonic-build`.** Rejected: an unpinned external tool in the build, absent from the image and CI.
- **`protoc-bin-vendored`.** Rejected: ships platform binaries inside a crate and still runs an external process.
- **Committing generated Rust.** Rejected: generated code would drift from the sources unless a check regenerates it, which again needs a compiler.
