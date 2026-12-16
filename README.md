# Ostrel

Ostrel is an RPC gateway written in Rust. Clients hold durable connections to it and act as **callers**, invoking operations by name, and **responders**, serving those operations in groups. Between them Ostrel enforces protobuf contracts, per-operation policy (timeouts from seconds to hours, delivery guarantees, retries, deduplication, quotas, stream flow control), authentication and CEL-based authorization, and emits traces, logs and metrics. Nodes are stateless; shared state lives in a pluggable Backend (in-memory or Redis).

> Status: pre-release. The design is complete; implementation proceeds milestone by milestone. Milestones M1 to M5 are delivered and M6, operations (traces, metrics, the audit log, the Admin API and `ostrel ctl`, the release image and the example manifests), is built and awaiting review; [`docs/milestones/`](docs/milestones/README.md) has the roadmap's state and [`docs/DEFERRED.md`](docs/DEFERRED.md) what is left for later.

## Documentation

Start with the [user guide](docs/guide/README.md): the [feature set](docs/guide/features.md), [deployment strategies](docs/guide/deployment.md), [connecting clients](docs/guide/connecting.md), and [contracts, calling and serving operations](docs/guide/contracts.md) in Rust.

- [Specification](docs/spec/README.md) — what Ostrel does, normatively.
- [Glossary](docs/GLOSSARY.md) — the ubiquitous language.
- [Architecture decisions](docs/adr/README.md) — every product and implementation decision.
- [Architecture](docs/ARCHITECTURE.md) — crates, layers and the dependency rule.
- [Testing](docs/TESTING.md) and [code style](docs/CODESTYLE.md) — how code is written here.
- [Milestones](docs/milestones/README.md) — the implementation roadmap.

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
