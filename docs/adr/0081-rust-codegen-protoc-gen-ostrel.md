# 0081. Rust codegen: what `protoc-gen-ostrel` writes, and what it refuses

- Status: Proposed
- Date: 2026-12-04

## Context

[§30.8](../spec/30-sdks-codegen.md) names the plugin, its invocation and its parameters, and says the plugin computes the canonical descriptor set exactly as the registry does ([§9.2](../spec/09-registry.md)). [§30.6](../spec/30-sdks-codegen.md) lists what a generated client stub carries. Neither fixes the module layout of the generated code, the names of its items, the defaults of the parameters [SD], how the embedded descriptor set travels, or how a snapshot of generated code is stored. Everything the stubs call is the caller runtime of `ostrel-sdk` as it merged ([ADR 0080](0080-rust-sdk-caller-runtime.md)): `Client::call`, `Call::of` and its options, `Completion`, `DeclaredError`, `CallError` and `Failure`.

Two forces shape the rest. The generated code is read and compiled by the people who call a contract, so it must compile under a strict lint profile without an attribute that silences anything and without a path that can fail at run time. And `ostrel-sdk` offers a caller no way to **construct** a `Failure`: every `Failure` comes from a `Final` frame or from an interruption the runtime itself stood in for.

## Decision

### What one invocation generates

1. **One contract per invocation.** Every file of `file_to_generate` must belong to one protobuf package, which must parse as a `ContractPackage`; files of two packages are refused (`MoreThanOneContract`) rather than generating two contracts whose embedded descriptor sets would both carry the other's closure. Several files of one package are one contract, as a contract of several files is ([§9.1](../spec/09-registry.md)).
2. **Only the generated files' services become ops.** A service of an imported file belongs to its own contract and is ignored. A service without an rpc generates nothing; a contract without a single op is refused (`NoOps`).
3. **The request is read through descriptors that keep its options.** `prost`'s own descriptor types declare no `(ostrel.op)`, and `prost` keeps no field a message does not declare, so a `CodeGeneratorRequest` decoded into them carries no Ostrel option at all. `request::Request` therefore keeps the request's files as the bytes `protoc` sent, and a build script hands them over the same way (`Request::of`).
4. **The options of an op** are its `(ostrel.op)` over its service's `(ostrel.service_defaults)`, read by their field numbers in Ostrel's own `ostrel/options.proto` whatever a contract's copy of that file declares, and merged field by field for the fields a stub reads: `dispatch`, `errors` (a non-empty list replaces), `group_selection` (mode and target separately) and `idempotency` (the key is a `oneof`, so one layer supplies it). This mirrors [§10.1](../spec/10-op-policy.md)'s layer rules for those fields; the cluster layer is not visible to a plugin.
5. **An op is deprecated** when the rpc or its service carries the standard `deprecated` option, the same rule a node's loaded op applies.

### What it refuses rather than writing code that cannot work

6. **A streaming exchange pattern and a `BROADCAST` dispatch are refused** (`UnsupportedExchangePattern`, `UnsupportedDispatch`). The caller runtime offers neither — its capabilities are `attach,moved,progress` — so a stub for them could not be written against it. Skipping those ops silently would hand the user a client missing methods.
7. **A request, response or declared-error type of another package is refused** (`TypeOutsideContract`). `rust_messages_path` names where one contract's messages are; there is no mapping from an imported package to the module its messages ended up in. Types of other packages inside a message's fields are untouched: a stub never names them.
8. **Two proto names that become one Rust item are refused** (`ClashingItems`), as is a contract name that takes an item every stub declares (`ReservedItem`) and two declared errors that become one variant (`ClashingDeclaredErrors`).

### Parameters [SD]

9. `lang` is required, and `lang=java|ts|python` is refused as unsupported by this release rather than ignored. A parameter of another language (`java_package`, `ts_import_extension`, `python_package`) with `lang=rust` is refused: it can only be a mistake.
10. **`rust_messages_path` is required** and has no default. No default can be right for every layout, and a wrong path surfaces as a confusing compile error in the user's own crate. It is parsed into a `MessagesPath` of `::`-separated Rust identifiers, so a path that cannot be a Rust path fails here.
11. **Failures are reported in a fixed order**, so one invocation always names the same first cause: entry syntax, unknown name, repeated name, missing `lang`, unknown language, unsupported language, a parameter of another language, missing `rust_messages_path`, and its value.

### The generated code

12. **Two files per contract**: `<package>.ostrel.rs`, the stub, and `<package>.ostrel.descriptor.rs`, which carries only the canonical descriptor set. The stub `include!`s it, which resolves next to the stub in both `protoc`'s output directory and a build script's `OUT_DIR`. The split keeps the stub a file a reviewer can read: the descriptor set of a contract and its closure is tens of kilobytes.
13. **The descriptor set is a byte-string literal.** A plugin cannot write a binary file: the `content` of a response's file is a protobuf string. It is written as `\xHH` escapes, sixteen bytes per line, so a change to the contract is a local diff. `CONTENT_HASH` beside it is the hash `ostrel-proto`'s `canonicalize` computes, which is the registry's one home for the rule.
14. **Items are named after the service they belong to**: `Orders` (the op constants), `OrdersClient`, and per op `OrdersCreateCall` and `OrdersCreateError`. Two services of one contract commonly share an op name (`Get`, `Create`), which unprefixed per-op types could not survive. [§30.5](../spec/30-sdks-codegen.md)'s `CreateError` is the one-service case of this.
15. **Op constants are `&'static str`.** An `OpId` cannot be built in a constant, and a generated `expect` is not acceptable in code a user compiles. The generator parses every constant as an `OpId` before writing it, so what a stub carries is validated text.
16. **A client parses its op ids once, at construction**, and carries them as `OpId`s: `OrdersClient::new(&Client) -> Result<Self, OpIdError>`. The error is unreachable for a stub this generator wrote; the alternative was a panic in a user's process, which a generated stub must never carry.
17. **An op with an `idempotency.key_field` answers `Result<…Call, MissingIdempotencyKey>`** from the client method, and the key is checked there, before anything is built. [§30.6](../spec/30-sdks-codegen.md) asks for a local `INVALID_ARGUMENT`, which would be a `CallError::Ostrel(Failure)`, and `ostrel-sdk` offers a caller no way to construct a `Failure`. Reporting it as `CallError::App` instead was rejected outright: `CallError::executed` answers `YES` for `App`, and a call that was never sent did not execute — a caller that believes it did may skip a repeat it is entitled to. A construction-time error makes the handling compulsory and says nothing false about execution.
18. **Every op's error union carries `Unreadable(UnreadableResult)`** beside the errors it declares: the responder reported an error type this revision does not declare, an error payload that does not decode as the type it names, or a response that does not decode. All three happen only after the handler ran, so answering them as `CallError::App` tells the truth about execution, and `wildcard_enum_match_arm` makes a user handle them.
19. **Awaiting a call answers `Result<Response, CallError<OpError>>`**, exactly [§30.6](../spec/30-sdks-codegen.md)'s shape. The call builder owns the typed request and encodes it when awaited, and `IntoFuture` gives the normative `orders.create(req).timeout(..).await` shape.
20. **`REQUIRED_RUNTIME` is `^<version of this generator>`**, which is semver's own spelling of "this release and every later one that cannot change the gateway protocol", and which needs no arithmetic on a version string. The binary and every SDK share one version line ([§30.9](../spec/30-sdks-codegen.md)). Nothing checks it yet: `ostrel-sdk` has no load-time check to call.
21. **The emitted code carries no lint attribute.** `#[allow]` is refused by this workspace, and `#[expect]` warns in a crate whose profile does not enable the lint, so generated code would pollute a user's build either way. The emitter is written to produce code that needs neither, which also means an `optional` key field is read through its default rather than through a closure of a bare method call.
22. **The handler trait is not generated by this work package.** [§30.7](../spec/30-sdks-codegen.md)'s trait takes a `Ctx` of the responder runtime, which arrives with the Rust SDK's responder runtime; the plan orders that after this work package. Emitting a trait that names a type no release has would make every stub fail to compile, which is worse than not emitting it.

### How it is checked

23. **A golden stub is committed** (`crates/ostrel-codegen/tests/golden/acme.orders.v1.ostrel.rs`) and compared line by line, so a review reads a diff of generated Rust rather than a blob; `OSTREL_UPDATE_GOLDEN=1` rewrites it. The example contract it is generated from has one home, `crates/ostrel-codegen/contracts`, and carries one op per shape the generator has to write.
24. **The stubs of that contract are compiled** by `ostrel-testkit`, whose build script generates the messages with `prost-build` and the stubs with this crate, the way a user generates both side by side. The dependency rules already allow that crate both `ostrel-sdk` and `ostrel-codegen`, so the check needs no change to them, and the generated code is compiled under the workspace's own lint profile.

## Consequences

- A contract whose ops the M1 runtime cannot serve cannot be generated at all, not even for its request-response ops. That is deliberate while the runtime serves one exchange pattern; when streams and broadcast arrive, the refusals in 6 become stubs.
- Every generated stub needs `ostrel-sdk` and `prost` in the user's crate, and nothing else. It does **not** set `CallHeader.descriptor_hash`, because `ostrel-sdk` does not re-export the `ContentHash` that `Call::compiled_from` takes, and requiring a user to depend on `ostrel-proto` for one log field is a worse trade.
- Decisions 17 and 18 are visible in every stub's API. If `ostrel-sdk` gains a way to report a caller-side failure — a public constructor for `Failure`, or a third `CallError` variant — 17 collapses into [§30.6](../spec/30-sdks-codegen.md)'s exact wording and 18 becomes unnecessary, and both are a breaking change to generated code. That is a reason to settle it before the first release, not after.
- Reading `(ostrel.op)` by field number against Ostrel's own descriptors is now written twice, here and in `ostrel-registry`, because the registry's helper is private to it and the dependency rules do not let a client crate depend on a domain crate. The rule has one natural home, `ostrel-proto`, which both may depend on.

## Alternatives considered

- **Generating one file per service.** Rejected: two files of one package would still be included into one module by most layouts, so the item names would clash anyway, and the descriptor set would be embedded once per service.
- **Embedding the descriptor set as base64 or hex decoded at run time.** Rejected: it needs a decoder in generated code, or a dependency a user did not ask for, to save a file that costs nothing.
- **A generic call builder shared by every op.** Rejected: `.target_group(..)` exists only on a `TARGETED` op ([§30.6](../spec/30-sdks-codegen.md)) and a key-field op answers a `Result`, so the per-op differences are in the type, not in its values.
- **Running `rustfmt` over the output.** Rejected: the same request must produce byte-identical output, which a generator that shells out to a binary it does not control cannot promise. The emitter wraps at the same width `rustfmt` does.
