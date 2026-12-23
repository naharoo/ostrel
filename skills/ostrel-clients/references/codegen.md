# Code generation: `protoc-gen-ostrel`

Ostrel stubs (a typed client per service, a Handler interface per service, declared-error unions, op constants, the embedded descriptor set) come from one generator, `protoc-gen-ostrel`. Messages come from each language's own protobuf generator, which you run alongside. gRPC is not involved. For the normative text fetch `docs/spec/30-sdks-codegen.md` from github.com/naharoo/ostrel at the tag matching the deployed version (see the pinned tag note in `SKILL.md`).

## Contents

- [Where the generator comes from](#where-the-generator-comes-from)
- [Which invocation to use](#which-invocation-to-use)
- [protoc](#protoc)
- [buf](#buf)
- [Rust: `build.rs` with `ostrel-codegen`](#rust-buildrs-with-ostrel-codegen)
- [Plugin parameters](#plugin-parameters)
- [What is generated](#what-is-generated)
- [Where message types come from](#where-message-types-come-from)
- [Refusals at generation](#refusals-at-generation)

## Where the generator comes from

`protoc-gen-ostrel` **is the `ostrel` binary** run under another name: when the executable's file name is `protoc-gen-ostrel` it reads a `CodeGeneratorRequest` on stdin and writes a `CodeGeneratorResponse` on stdout (nothing else ever reaches stdout). You get the binary from a release: the static musl binaries `ostrel-x86_64-unknown-linux-musl` and `ostrel-aarch64-unknown-linux-musl` with `SHA256SUMS` on the project's GitHub releases, or `/usr/local/bin/ostrel` inside the image `ghcr.io/naharoo/ostrel:<version>` (distroless, no shell: copy the file out, for example with `docker create` and `docker cp`). Use the version that matches the deployed gateway: stubs declare the SDK runtime range they need and the SDK refuses a stub generated for another range. Then link it:

```sh
mkdir -p tools
cp ostrel-x86_64-unknown-linux-musl tools/ostrel && chmod +x tools/ostrel
ln -s ostrel tools/protoc-gen-ostrel          # or: ln -s "$(command -v ostrel)" tools/protoc-gen-ostrel
```

The release musl binaries are Linux builds; on macOS use the image's binary through a Linux container, or ask the user how they obtain a native `ostrel`. Generation is safe to run freely (it writes only the output directory); it does not talk to any cluster.

## Which invocation to use

| Situation | Use |
|---|---|
| The project already uses `buf` | the `buf.gen.yaml` local-plugin config |
| Plain `protoc` or a build tool that shells out to it (Gradle, Make, CI scripts) | `protoc --plugin=... --ostrel_out=...` |
| A Rust crate that compiles its messages with `prost-build` | `ostrel-codegen` from `build.rs`, no external binary at all |

In every case run the language's message generator in the same step, over the same files and include paths, so stubs and messages agree. `ostrel/options.proto` must be on the include path (`-I`, a `buf` dependency directory, or `protox` include dir): see `SKILL.md` for obtaining it.

## protoc

```sh
# Rust (stubs only; messages by prost-build in build.rs or protoc-gen-prost)
protoc -Iproto -Ivendor --plugin=protoc-gen-ostrel=tools/protoc-gen-ostrel \
  --ostrel_out=lang=rust,rust_messages_path=crate::pb:src/gen \
  proto/acme/orders/v1/orders.proto

# Java: messages by protoc itself, stubs by the plugin (java_package: where the stubs go)
protoc -Iproto -Ivendor --plugin=protoc-gen-ostrel=tools/protoc-gen-ostrel \
  --java_out=gen --ostrel_out=lang=java,java_package=com.acme.orders.v1:gen \
  proto/acme/orders/v1/orders.proto

# TypeScript: messages by protobuf-es v2 (protoc-gen-es), stubs by the plugin
protoc -Iproto -Ivendor --plugin=protoc-gen-ostrel=tools/protoc-gen-ostrel \
  --plugin=protoc-gen-es=node_modules/.bin/protoc-gen-es \
  --es_out=gen --es_opt=target=ts,import_extension=js \
  --ostrel_out=lang=ts:gen \
  proto/acme/orders/v1/orders.proto

# Python: messages and type stubs by protoc, stubs by the plugin
protoc -Iproto -Ivendor --plugin=protoc-gen-ostrel=tools/protoc-gen-ostrel \
  --python_out=gen --pyi_out=gen --ostrel_out=lang=python:gen \
  proto/acme/orders/v1/orders.proto
```

The `--ostrel_out=<parameters>:<directory>` form takes comma-separated parameters before the colon. The TS and Python lines are the invocations the project's own consumer checks use; the Java and Rust ones follow the same shape (`java_package` and `rust_messages_path` are the parameters those languages require). Pass every file of the contract package, and generate the **whole contract**: the plugin embeds the canonical descriptor set it computes from the request, exactly as the Registry does, so its hash equals what a push will produce.

## buf

```yaml
# buf.gen.yaml
version: v2
plugins:
  - local: protoc-gen-ostrel          # on PATH, or an absolute/relative path to the symlink
    out: gen
    opt: [lang=ts]                    # lang=rust|java|ts|python plus that language's parameters
  - local: protoc-gen-es              # messages for TypeScript; use the generator of your language
    out: gen
    opt: [target=ts, import_extension=js]
```

Add `ostrel/options.proto` to the module (vendored under a directory the module includes) so `buf generate` and `buf build` see it. `buf build -o orders.binpb` gives the descriptor set for `ostrel contract check --package <pkg> --descriptor-set orders.binpb`. Java and Python use the language's built-in buf plugins for messages (`buf.build/protocolbuffers/java`, `buf.build/protocolbuffers/python` plus the `pyi` plugin); Rust projects usually prefer `build.rs`.

## Rust: `build.rs` with `ostrel-codegen`

A Rust crate that already compiles messages with `prost-build` can add the stubs in the same build, with no external plugin: `ostrel-codegen` provides `StubServiceGenerator`, a `prost_build` service generator.

```toml
[dependencies]
ostrel-sdk = "<the version matching the gateway>"
prost = "0.14"
tokio = { version = "1", features = ["macros", "rt-multi-thread", "signal"] }

[build-dependencies]
ostrel-codegen = { version = "<same version>", features = ["prost-build"] }
prost-build = "0.14"
protox = "0.10"
```

```rust
// build.rs
use ostrel_codegen::parameters::MessagesPath;
use ostrel_codegen::service_generator::StubServiceGenerator;
use std::{error::Error, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=contract");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR")?);
    let mut compiler = protox::Compiler::new(["contract"])?;   // contract/ holds ostrel/options.proto and your package
    compiler
        .include_imports(true)
        .include_source_info(true)
        .open_file("acme/orders/v1/orders.proto")?;
    let stubs = StubServiceGenerator::new(
        compiler.encode_file_descriptor_set(),
        MessagesPath::this_module(),
    );
    prost_build::Config::new()
        .out_dir(out_dir)
        .service_generator(Box::new(stubs))
        .compile_fds(compiler.file_descriptor_set())?;
    Ok(())
}
```

```rust
// src/lib.rs or main.rs
mod orders {
    include!(concat!(env!("OUT_DIR"), "/acme.orders.v1.rs"));
}
use orders::{Orders, OrdersClient, OrdersHandler, OrdersCreateError};
```

`prost` writes the module for the package and the hook appends the stub of each package that declares an op to it, so messages and stubs share one module (`MessagesPath::this_module()`). A contract the hook cannot write becomes a `compile_error!`. The Cargo dependency versions shown are those the project's own consumer check builds with; match `ostrel-sdk` and `ostrel-codegen` to the deployed gateway version. The alternative is the plugin, with `lang=rust,rust_messages_path=<module path>`, which writes `<package>.ostrel.rs` (header: include it in a module of its own, `mod acme_orders_v1 { include!("acme.orders.v1.ostrel.rs"); }`).

## Plugin parameters

| Parameter | Language | Meaning |
|---|---|---|
| `lang=rust\|java\|ts\|python` | all | required |
| `rust_messages_path=crate::pb` | Rust | where the `prost` message types live; **required** for Rust |
| `java_package=com.acme.orders.v1` | Java | package of the stubs; defaults to the `java_package` file option of the contract's first file; **required** where that is unset |
| `ts_import_extension=.js\|none` | TypeScript | extension on the stub's relative imports; default `.js` |
| `python_package=my.root` | Python | optional root prefix for the `_pb2` modules, which are otherwise named from the proto file paths |

A parameter of another language is refused.

## What is generated

Per service: a typed **client**, a **Handler** (a Rust trait, Java interface, TS interface, Python abstract class) with one method per op, a **declared-error union** per op, **op constants** (`Orders::CREATE` = `"acme.orders.v1.Orders/Create"`), and, per contract: the **canonical descriptor set**, its **content hash**, and the **runtime range** the stubs need.

| Language | Output |
|---|---|
| Rust | `<package>.ostrel.rs` (plugin) or appended to the `prost` module (hook): `OrdersClient`, `OrdersHandler`, `Orders::CREATE`, `OrdersCreateError` enums, per-op call and handle types, `DESCRIPTOR_SET`, `CONTENT_HASH`, `REQUIRED_RUNTIME` |
| Java | one class per service (`Orders` with nested `Client`, `Handler`, `Ops`, error `sealed interface`s of records) plus a descriptor class (for `acme.orders.v1`: `AcmeOrdersV1Descriptor`); messages are named by the classes protoc gives them (for example `OrdersOuterClass.CreateOrderRequest`) |
| TypeScript | `<name>_ostrel.ts` beside protobuf-es's `<name>_pb.ts`: `OrdersClient`, `OrdersHandler`, `ordersHandlers(handler)`, `Orders.CREATE`, error unions, `DESCRIPTOR_SET`, `CONTENT_HASH`, `REQUIRED_RUNTIME` |
| Python | `<name>_ostrel.py` beside `<name>_pb2.py`: `OrdersClient`, `OrdersHandler`, `orders_handlers(handler)`, `Orders` constants, error classes, `DESCRIPTOR_SET`, `CONTENT_HASH` |

**Hash and range checks.** The stub embeds the content hash of the contract it was generated from and a semver range of SDK runtimes it needs. If the runtime you link is outside that range, the build or first use fails rather than misbehaving at runtime: at compile time in Rust (`require_runtime`) and TypeScript (`tsc` rejects the stub's runtime assertion, and importing it also checks), when a client or the Handlers are built in Java, and when the stub module is imported in Python. The fix is always to regenerate the stubs with the plugin of the version matching the SDK you link, or align the SDK version.

Generated modules are marked as generated ("Do not edit"); commit them or generate in the build, but never edit them. A name a language cannot write legally is refused, not changed.

## Where message types come from

| Language | Messages | Notes |
|---|---|---|
| Rust | `prost` (`prost-build`) | `rust_messages_path` names the module they live in |
| Java | `protobuf-java` (`protoc --java_out`) | add `com.google.protobuf:protobuf-java` |
| TypeScript | `@bufbuild/protobuf` v2 with `protoc-gen-es` (`target=ts`) | the stubs import `<name>_pb.js` |
| Python | `protobuf` (official) with `--python_out` and `--pyi_out` | stubs import `<name>_pb2` |

## Refusals at generation

- A streaming op with an idempotency key or Broadcast dispatch is refused at generation (the registry refuses it too).
- Two fields of one message whose camel-case names coincide (`v2key` with `v2_key`, `order_id` with `orderID`) are refused in every language: `camel-case name of field 'v2key' conflicts with field 'v2_key'`. Rename one field (wire-compatible).
- A name a language cannot write (a reserved word that cannot be escaped) is refused with an error naming it.
- Stubs generated for an op but pushed to a Registry whose latest revision differs: a Responder's registration is accepted only if the contracts are compatible (see `references/registry.md`), so push the contract before deploying a Responder built from a newer additive revision.
