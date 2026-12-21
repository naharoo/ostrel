# Ostrel

Ostrel is an RPC gateway written in Rust. Clients hold durable connections to it and act as **callers**, invoking operations by name, and **responders**, serving those operations in groups. Between them Ostrel enforces protobuf contracts, per-operation policy (timeouts from seconds to hours, delivery guarantees, retries, deduplication, quotas, stream flow control), authentication and CEL-based authorization, and emits traces, logs and metrics. Nodes are stateless; shared state lives in a pluggable Backend (in-memory or Redis).

> Status: the roadmap of the specification is delivered, milestones M1 to M10. Ostrel is a gateway with in-memory and Redis Backends, gRPC and HTTP edges, payload encryption, the control-plane UI and Admin API, and SDKs for Rust, Java, TypeScript and Python, published to crates.io, npm, PyPI and Maven Central with the container image. [`docs/DEFERRED.md`](docs/DEFERRED.md) is the register of what was left out on purpose, and what each row costs while it waits; [`docs/milestones/`](docs/milestones/README.md) is the archive of the plans.

## Documentation

Start with the [user guide](docs/guide/README.md): the [feature set](docs/guide/features.md), [deployment strategies](docs/guide/deployment.md), [connecting clients](docs/guide/connecting.md), and [contracts, calling and serving operations](docs/guide/contracts.md) in Rust.

- [Specification](docs/spec/README.md) — what Ostrel does, normatively.
- [Glossary](docs/GLOSSARY.md) — the ubiquitous language.
- [Architecture decisions](docs/adr/README.md) — every product and implementation decision.
- [Architecture](docs/ARCHITECTURE.md) — crates, layers and the dependency rule.
- [Testing](docs/TESTING.md) and [code style](docs/CODESTYLE.md) — how code is written here.
- [Deferred work](docs/DEFERRED.md) — what was left out on purpose, and who takes it.
- [Milestones](docs/milestones/README.md) — the archive of the delivered roadmap.

## Development

Prerequisites: [rustup](https://rustup.rs) (the toolchain in `rust-toolchain.toml` is installed automatically), [just](https://github.com/casey/just), [cargo-nextest](https://nexte.st), [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), and Docker for Redis-backed and end-to-end tests.

```sh
just            # list recipes
just ready      # the full gate: format, lints, architecture check, tests, docs, dependency policy
just test       # unit, integration and conformance tests
just e2e        # end-to-end tests (Docker)
```

Contributors and coding agents follow [AGENTS.md](AGENTS.md).

## License

[Apache License 2.0](LICENSE).
