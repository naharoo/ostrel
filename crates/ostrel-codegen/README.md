# ostrel-codegen

The stub generator of [Ostrel](https://github.com/naharoo/ostrel), an RPC gateway: it writes the typed client, the
handler trait and the declared-error union of a protobuf contract for Rust, Java, TypeScript and Python. It runs
as the `protoc` plugin `protoc-gen-ostrel` (`ostrel` binary) or, with the `prost-build` feature, as a service
generator inside a `build.rs` that compiles its messages with `prost-build`.

Licensed under the Apache License 2.0.
