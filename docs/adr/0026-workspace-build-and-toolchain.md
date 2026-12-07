# 0026. Workspace, build and toolchain

- Status: Accepted. Amended by [0133](0133-the-roadmap-after-m2-rescoped.md) in when the other SDK directories are created
- Date: 2026-12-03

## Context

L6 ([0001](0001-product-scope.md)) makes Ostrel one Cargo workspace producing one binary. With many crates and heavy dependencies (AWS SDK, tonic, axum, askama, rmcp), build times and version drift become real costs. Humans, agents and CI also need a single, identical definition of "done".

## Decision

**Workspace.**

- One Cargo workspace, resolver 3, edition 2024.
- Every external dependency is declared once in `[workspace.dependencies]`, so all crates share one version and the build cache is reused maximally.
- `[workspace.package]` and `[workspace.lints]` are inherited by every crate.
- Heavy dependencies (aws-sdk-*, askama, rmcp, tonic/axum) appear only in the crates that need them, never in foundation or domain crates, so touching core does not rebuild the world.
- cargo-hakari is adopted only if feature-unification rebuilds become a measured problem. No Bazel or Buck.

**Toolchain.** Pinned in `rust-toolchain.toml` to 1.100.1. `rust-version` (MSRV) equals the pin until 1.0 and is bumped freely before then.

**Lints.** Strict clippy profile, including restriction lints for `unwrap`, `panic` and indexing. `#[allow]` is denied in favour of `#[expect(…, reason = "…")]`.

**Single entry point: `just`.** `just ready` is the done-gate: format check, clippy with `-D warnings`, architecture check ([0023](0023-clean-architecture-crate-dependency-rule.md)), nextest, doc build with `-D warnings`, and cargo-deny. CI, humans and agents run the same recipes.

**CI.** GitHub Actions is the reference CI for this repository, but every CI job is a thin wrapper over a `just` recipe, so the gate is portable to whatever CI a contributor's or user's company runs. Ostrel's own operational features (`contract check`/`push`, `config check`) are CLI commands usable from any CI.

**Agent guardrails.** Per-edit format and check hooks and a finish gate are configured for OpenCode (`.opencode/plugins/rust-guard.ts`) and Claude Code (`.claude/settings.json`), both calling `.agents/hooks/rust-agent-check.sh`. Lint tables, `clippy.toml`, `rustfmt.toml`, `rust-toolchain.toml`, `deny.toml` and hook settings change only with the maintainer's approval.

**Other SDKs.** The Java, TypeScript and Python SDK directories (`sdks/*`) are created when milestone M3 starts, not before.

## Consequences

- One dependency version per crate across the workspace simplifies upgrades and auditing, but a single crate cannot pin a different version without a workspace-wide decision.
- Keeping heavy dependencies at the edges keeps incremental builds of domain crates fast.
- The done-gate is identical locally and in CI, so "works on my machine" gaps shrink.
- Agents cannot relax lints or the gate on their own.
- Pinning to a recent toolchain as MSRV excludes users on older compilers before 1.0.
