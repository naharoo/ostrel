# 0575. The aws-kms provider uses the SDK's default TLS on aws-lc-rs, because ring needs a legacy stack or a dependency the rules do not allow

- Status: Accepted
- Date: 2026-12-16

## Context

Decision 3 of M7 fixes `aws-sdk-kms` and `aws-config` in `ostrel-crypto`, behind the cargo feature `aws-kms`, and asks for the locked versions to be read for a transport on `rustls` with `ring` before code; where only `aws-lc-rs` is possible, `aws-lc-sys` compiles C and the musl cross build needs `cmake` (approved by the maintainer).

Read at the versions locked: `aws-sdk-kms` 1.137.0, `aws-config` 1.15.0, `aws-smithy-runtime` 1.17.1, `aws-smithy-http-client` 1.6.1.

- `default-https-client` (the SDK default) selects `aws-smithy-http-client/rustls-aws-lc`: rustls 0.23 on `aws-lc-rs`.
- A modern client on `ring` exists as `aws-smithy-http-client/rustls-ring`, but no feature of `aws-sdk-kms` or `aws-config` selects it; the only way is a direct dependency on `aws-smithy-http-client` and building the client by hand. `docs/architecture/dependency-rules.toml` allows `aws-sdk-kms` and `aws-config` in `ostrel-crypto`, no other `aws-*` crate.
- `legacy-https-client` (`aws-smithy-runtime/tls-rustls`) is on `ring` but on the superseded stack, hyper 0.14 with rustls 0.21 and its webpki, which a node would carry beside the hyper 1 and rustls 0.23 it already has; and `aws-config` ships its web identity and container credential providers only with `default-https-client`.

## Decision

`aws-sdk-kms` and `aws-config` are declared once in `[workspace.dependencies]` with default features off and `default-https-client`, `rt-tokio` and `behavior-version-latest` on: TLS is rustls on `aws-lc-rs`, the SDK's supported default. `aws-config` loses its default `sso` and `credentials-process` features: a node reads the environment, EKS Pod Identity and IRSA, never an SSO profile.

`aws-lc-sys` compiles C, so the release build (`just dist`, which now builds `ostrel` with `--features aws-kms`) needs `cmake` beside zig for the musl targets; every environment that runs `just dist` (the release workflows, a developer's machine, the build container of the gate) must provide it. The default build and `ostrel dev` do not enable the feature and compile none of it.

The node's own TLS names `ring` explicitly everywhere. With the feature on, rustls holds two providers and would refuse code that asks for the process default, so the aws-kms provider's construction installs `ring` as the process default when none is installed.

## Consequences

A second TLS provider in the release binary (about the size of `ring` again) and a C toolchain in the release build. A dependency on one provider only is possible later by allowing `aws-smithy-http-client` in the dependency rules.

## Alternatives considered

- `legacy-https-client`: ring, but the legacy stack, and no web identity provider in `aws-config`.
- A direct `aws-smithy-http-client` with `rustls-ring`: outside the dependency rules, which the maintainer owns.
- A hand-written client: rejected by decision 3.
