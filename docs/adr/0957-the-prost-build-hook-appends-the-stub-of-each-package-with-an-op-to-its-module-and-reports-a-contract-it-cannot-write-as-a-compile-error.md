# 0957. The `prost_build` hook appends the stub of each package with an op to its module and reports a contract it cannot write as a compile error

- Status: Accepted
- Date: 2026-12-19

## Context

[§30.8](../spec/30-sdks-codegen.md) lets a Rust project generate its stubs in `build.rs` through `ostrel-codegen` hooked into `prost_build::Config::service_generator`. `prost_build::ServiceGenerator` is called once per service with a `Service` that has no `(ostrel.op)` option (`prost` drops what its descriptor types do not declare), once per file with `finalize`, and once per package that has a service with `finalize_package`. It returns nothing, so it has no way to fail. A stub is of a whole contract: the content hash, the descriptor set and the runtime range are of the package, not of a service.

## Decision

`ostrel_codegen::service_generator::StubServiceGenerator::new(descriptor_set, messages)` is the generator. It is configured with the encoded `FileDescriptorSet` the build compiled (which keeps every option; a build may compile several packages) and the path the stub reaches the messages through, `MessagesPath::this_module()` (`self`) when `prost` writes them into the module the stub is appended to.

- `generate` and `finalize` write nothing. `finalize_package(package, buf)` reads the contract of the package from the files of the package and their transitive imports only, which is what `protoc` puts in a plugin's request and what `ostrel contract push` uploads, so the stub's content hash and descriptor set are the registry's whatever else the build compiles. That holds only while the files pushed (or given to `protoc`) are the files of the package that the build compiles: a file of the package that the build compiles and the push leaves out, and that nothing imports, is in the hook's hash and not in the registry's. The hook appends the Rust stub to `buf`, the module `prost` wrote for the package's messages.
- The descriptor set is part of the appended text, where the plugin's stub includes a file next to it (`rust::generate_inline`).
- A package of the set that declares no op is left alone. A contract the stub cannot be written for, a set that does not link, or a package the set lacks, appends `compile_error!("<the refusal the plugin would answer>");`, so the build fails at the module with the plugin's own message, and a generator that cannot return an error does not panic.

`prost-build` is an optional dependency of `ostrel-codegen` (Apache-2.0, already in the workspace) behind the cargo feature `prost-build`, off by default, and `service_generator` exists only with it. A `build.rs` that uses the hook enables the feature; the `ostrel` binary and the plugin never link `prost-build` and what it pulls in (`syn`'s printer `prettyplease`, `petgraph`, `regex`, `tempfile`). The hook implements `prost_build::ServiceGenerator`, so `prost-build` is a public dependency of the feature: `ostrel-codegen` follows the minor of `prost-build` its hook is written for, and a project on another minor of `prost-build` uses the plugin instead. `tempfile` is a dev-dependency.

## Consequences

The stub's text is not under `prost`'s formatter control: `prost_build` formats the module it writes, so the module is formatted once, by it. Everything the stub names unqualified sits in the module of the package beside the messages, and the stub names the messages without a path (`Message`, `outer::Inner`), as `rustc`'s `unused_qualifications` would otherwise report `self::Message`. So a message or enum named like an item of the stub would clash, and so would the module `prost` writes beside a message that has a nested message, a nested enum or a `oneof` (`message Fmt { enum K {} }` gives `pub mod fmt`, over `use std::fmt`, which `rustc` rejects as E0255; a module `std`, `prost`, `ostrel_sdk` or `core` hides the paths the stub writes). It is refused, not worked around, because the stub names `std`, `fmt`, `prost` and `ostrel_sdk` in paths a generator cannot rename without making the stub unlike the plugin's, and a message named `Fmt` with nested types is rare enough that renaming it is the cheaper course. The generator refuses it, with the plugin's own message for a name every stub already uses (or for two names that become one item), as a `compile_error!`, and so does the plugin when `rust_messages_path` is `self`: a stub only ever holds code that compiles.

The text the hook writes is compiled in the gate: `ostrel-contract-fixtures` generates `acme.billing.v1` through the hook and its tests serve and call the stub against `ostrel-sdk`. The exact text is pinned against the plugin's own stub with its `include!` replaced by the descriptor file's declaration.
