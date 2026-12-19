# 0957. The `prost_build` hook appends the stub of each package with an op to its module and reports a contract it cannot write as a compile error

- Status: Accepted
- Date: 2026-12-19

## Context

[§30.8](../spec/30-sdks-codegen.md) lets a Rust project generate its stubs in `build.rs` through `ostrel-codegen` hooked into `prost_build::Config::service_generator`. `prost_build::ServiceGenerator` is called once per service with a `Service` that has no `(ostrel.op)` option (`prost` drops what its descriptor types do not declare), once per file with `finalize`, and once per package that has a service with `finalize_package`. It returns nothing, so it has no way to fail. A stub is of a whole contract: the content hash, the descriptor set and the runtime range are of the package, not of a service.

## Decision

`ostrel_codegen::service_generator::StubServiceGenerator::new(descriptor_set, messages)` is the generator. It is configured with the encoded `FileDescriptorSet` the build compiled (which keeps every option; a build may compile several packages) and the path the stub reaches the messages through, `MessagesPath::this_module()` (`self`) when `prost` writes them into the module the stub is appended to.

- `generate` and `finalize` write nothing. `finalize_package(package, buf)` reads the contract of the package from the files of the package and their transitive imports only, which is what `protoc` puts in a plugin's request and what `ostrel contract push` uploads, so the stub's content hash and descriptor set are the registry's whatever else the build compiles, and appends the Rust stub to `buf`, the module `prost` wrote for the package's messages.
- The descriptor set is part of the appended text, where the plugin's stub includes a file next to it (`rust::generate_inline`).
- A package of the set that declares no op is left alone. A contract the stub cannot be written for, a set that does not link, or a package the set lacks, appends `compile_error!("<the refusal the plugin would answer>");`, so the build fails at the module with the plugin's own message, and a generator that cannot return an error does not panic.

`prost-build` becomes a dependency of `ostrel-codegen` (Apache-2.0, already in the workspace), and `tempfile` a dev-dependency.

## Consequences

The stub's text is not under `prost`'s formatter control: `prost_build` formats the module it writes, so the module is formatted once, by it. Everything the stub names unqualified sits in the module of the package beside the messages, so a message named like an item of the stub clashes, as it does in the plugin's `rust_messages_path` form when the messages are in the same module.
