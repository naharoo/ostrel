# 4. Repository, crates, build

## 4.1 Layout

```
ostrel/
├── Cargo.toml                  # [workspace]: shared package fields, dependencies and lints
├── Cargo.lock
├── justfile                    # the single entry point for build, test and gate commands
├── rust-toolchain.toml         # pinned toolchain
├── clippy.toml, rustfmt.toml, deny.toml   # [SD] lint thresholds, formatting, and the dependency policy (§4.2)
├── README.md, LICENSE
├── AGENTS.md, CLAUDE.md        # [SD] the rules every agent and every contributor follows
├── .agents/hooks/              # [SD] the check the agent tools run after an edit and when they finish
├── .opencode/, .claude/, opencode.jsonc   # [SD] the agent tools' own configuration, plugin and skills
├── .rust-agent.env             # [SD] the settings of those hooks
├── .cargo/config.toml          # [SD] cargo's settings for the workspace
├── .dockerignore               # [SD] what the image build leaves out of its context
├── crates/
│   ├── ostrel/                 # the binary: clap subcommands; the composition root (only place wiring concrete adapters)
│   ├── ostrel-gateway-proto/   # [SD] ostrel/options.proto, ostrel/gateway/v1/*.proto, generated Rust; descriptor canonicalisation and
│   │                           # content hash (§9.2), shared by registry, SDK and codegen; published, packages its protos inside itself
│   ├── ostrel-proto/           # [SD] ostrel/internal/v1 records stored in the Backend, generated Rust (not published, not public API)
│   ├── ostrel-values/          # [SD] Ts (Backend time), NodeId, DekId and the frame-field bounds: shared by the server crates, never published
│   ├── ostrel-config/          # cluster config schema, YAML loading, structural validation (§7)
│   ├── ostrel-backend/         # Backend trait, types, capabilities, Clock, conformance test suite (as a lib)
│   ├── ostrel-auth/            # authorization server, resource server, JWKS cache, CEL env, attributes
│   ├── ostrel-crypto/          # [SD] payload encryption, KeyProvider, providers (static; aws-kms behind a feature)
│   ├── ostrel-registry/        # contract storage logic, descriptor pools, option parsing, Op Policy layer merge
│   │                           # and caps (§7.2–§7.3), semantic rules, compat checker
│   ├── ostrel-core/            # call lifecycle, caller tightening and policy snapshot, outcomes, retries, dedup logic,
│   │                           # broadcast/collect, streams, reapers, cancellation, attachments
│   ├── ostrel-backend-memory/  # in-memory adapter
│   ├── ostrel-backend-redis/   # Redis adapter (Lua scripts, key schema)
│   ├── ostrel-edge-grpc/       # gRPC listener: Gateway service (Invoke, Attach, Cancel, GetCall, Session)
│   ├── ostrel-edge-http/       # HTTP+SSE listener, JSON transcoding
│   ├── ostrel-control/         # Admin API, UI (askama + htmx), MCP endpoint, control auth
│   ├── ostrel-codegen/         # protoc plugin implementation + per-language templates
│   ├── ostrel-sdk/             # Rust SDK runtime
│   ├── ostrel-sdk-conformance/ # [SD] the scripted node and the scenario runner that play sdks/conformance against the driver of an SDK (not published)
│   ├── ostrel-testkit/         # [SD] shared test utilities, chaos helpers, in-process node
│   ├── ostrel-bench/           # [SD] `just bench`: real nodes over the SDK, tables of latencies and costs (not published)
│   └── ostrel-e2e/             # end-to-end, multi-node, chaos and milestone acceptance tests (not published)
├── xtask/                      # repository tooling (`cargo xtask arch`: crate dependency rule check; `cargo xtask links`: every intra-repository link of the Markdown files resolves; `cargo xtask account-guard`: no tracked file identifies an AWS account)
├── scripts/                    # [SD] release, image and `kind` acceptance scripts the justfile and the workflows call
├── .github/workflows/          # [SD] `ci.yml` (the gate, the end-to-end shards, `kind`) and `release.yml` (binaries and image)
├── .config/nextest.toml        # [SD] test groups and the CI profile
├── .openidea/                  # [SD] a `.gitignore` for the per-user state of an IDE
├── Dockerfile                  # [SD] the release image on the prebuilt binary (§4.3)
├── sdks/                       # created when M9 starts
│   ├── java/                   # Gradle project: io.github.naharoo:ostrel-sdk (runtime), io.github.naharoo:ostrel-testkit (Java packages io.github.naharoo.ostrel.*)
│   ├── ts/                     # npm workspace: @naharoo/ostrel-sdk, @naharoo/ostrel-testkit
│   └── python/                 # pyproject: ostrel (runtime; the test kit is the `testkit` extra)
├── proto/ostrel/               # canonical .proto sources: the gateway and options files are links to the files that live inside ostrel-gateway-proto, so that its package holds them; the internal records are here
├── proto/examples/             # [SD] the example contracts every language's fixtures and goldens use
├── deploy/examples/            # example Kubernetes manifests (§6.1)
├── examples/                   # end-to-end demo scripts per milestone (§31)
└── docs/                       # spec, glossary, ADRs, architecture, testing and code-style guides
```

Unit tests live next to the code they test, integration tests in each crate's `tests/`, cross-crate tests in `ostrel-e2e` ([`docs/TESTING.md`](../TESTING.md)).

`ostrel-crypto`, `ostrel-testkit`, `ostrel-contract-fixtures` and `ostrel-bench` are [SD] additions to the accepted crate list (L126); `ostrel-config`, `ostrel-e2e` and `xtask` are added by [ADR 0023](../adr/0023-clean-architecture-crate-dependency-rule.md), which also fixes the allowed dependencies between crates. Layer roles and the dependency rule are described in [`docs/ARCHITECTURE.md`](../ARCHITECTURE.md); the machine-checked rules are in [`docs/architecture/dependency-rules.toml`](../architecture/dependency-rules.toml).

## 4.2 Toolchain and dependencies [SD]

- Rust stable pinned in `rust-toolchain.toml`; MSRV equals the pin until 1.0; edition 2024 ([ADR 0026](../adr/0026-workspace-build-and-toolchain.md)).
- Async runtime: `tokio` (multi-threaded).
- Recommended crates (implementers MAY substitute equivalents; record in an ADR). Every external dependency is declared once in `[workspace.dependencies]`, only in the crates allowed to use it ([ADR 0026](../adr/0026-workspace-build-and-toolchain.md)), and licensed per [ADR 0027](../adr/0027-licensing-and-dependency-policy.md):

| Purpose | Crate |
|---|---|
| gRPC | `tonic`, `prost`, `prost-types` |
| Runtime descriptors | `prost-reflect` (with `serde` feature for JSON mapping) |
| HTTP | `axum`, `hyper`, `tower`, `tower-http` |
| Redis | `fred` or `redis` (async, RESP3, TLS, Sentinel) |
| CEL | the cel-rust project (`cel-interpreter`, newer releases published as `cel`; see [§25.6.4](25-auth.md) for type-checking caveat) |
| JWT/JOSE | `jsonwebtoken` or `josekit` |
| Password hashing | `argon2` |
| AEAD | `aes-gcm` |
| AWS KMS | `aws-sdk-kms`, `aws-config` |
| Templates | `askama` (+ htmx served as an embedded static asset) |
| Static assets embedding | `rust-embed` or `include_dir` |
| MCP | `rmcp` (official Rust MCP SDK) |
| Telemetry | `tracing`, `tracing-subscriber` (JSON), `opentelemetry`, `opentelemetry-otlp`, `tracing-opentelemetry`, `prometheus-client` |
| CLI | `clap` (derive) |
| Config | `serde`, `serde-saphyr` (`serde_yaml` is archived; choice recorded in [ADR 0043](../adr/0043-config-yaml-parsing-and-schema-interpretation.md)), `thiserror`; durations use Ostrel's own grammar in `ostrel-config` ([ADR 0049](../adr/0049-ostrel-duration-grammar.md)) |
| IDs | `uuid` (v7) |

## 4.3 Build outputs

- One statically linkable binary `ostrel` (Linux x86_64 and aarch64 musl targets [SD]); container image `ostrel:<version>` based on `gcr.io/distroless/static` [SD].
- The image is published as `ghcr.io/naharoo/ostrel:<version>`, for linux/amd64 and linux/arm64, when the maintainer pushes the tag `v<version>`, and no `latest` is published; it runs as the numeric user 65532 with `serve` as its default command, has no shell, and carries the `org.opencontainers.image.*` labels. `ostrel version` reports which of `test-clock` and `profiling` the binary was built with, and a release is built only if both are off [SD].
- The UI's static assets (htmx, CSS, icons) MUST be embedded in the binary.
- Each SDK is published from `sdks/*` with the same version number as the binary ([§30.9](30-sdks-codegen.md)); Rust publishes `ostrel-gateway-proto`, `ostrel-sdk` and `ostrel-codegen` ([ADR 0908](../adr/0908-rust-publishes-ostrel-gateway-proto-ostrel-sdk-and-ostrel-codegen-the-internal-records-stay-in-an-unpublished-crate-and-the-rust-test-kit-stays-in-the-repository.md)).
