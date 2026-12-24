# Ostrel — agent instructions

Ostrel is an RPC gateway in Rust: callers invoke operations by name, responders serve them, Ostrel enforces contracts and policy, and all shared state lives in a pluggable Backend. These rules bind every change, by humans and agents alike.

Roadmap work in progress: read `docs/milestones/README.md` before implementing a work package.

## Where things are

| Need | Read |
|---|---|
| What to build | `docs/spec/README.md` (index; read only the sections your task needs) |
| Words to use | `docs/GLOSSARY.md` |
| Why things are as they are | `docs/adr/README.md` |
| Crate layers and allowed dependencies | `docs/ARCHITECTURE.md`, `docs/architecture/dependency-rules.toml` |
| How to test | `docs/TESTING.md` |
| How to write a test that cannot fail intermittently | `.opencode/skills/deterministic-tests/SKILL.md` |
| How to write code and comments | `docs/CODESTYLE.md` |
| What is deliberately left for later | GitHub issues labelled `deferred` ([`docs/DEFERRED.md`](docs/DEFERRED.md) points to them) |

## Rules

1. **Ubiquitous language.** Use `docs/GLOSSARY.md` terms in code, tests, logs, docs and commits. Never use its banned synonyms (provider/worker/callee/server → Responder; broker/store → Backend; scatter → Broadcast). A concept without a term gets one added to the glossary first.
2. **Test first, always.** Write the test, run it, see it fail, write the code, run until green — fixing the code, never bending the test. Test every illegal argument, violated precondition and unsupported case, asserting that it fails loudly with the exact error. Details: `docs/TESTING.md`. Every test is deterministic by construction: before writing, changing or reviewing a test, and whenever a test fails once and passes on a rerun, follow `.opencode/skills/deterministic-tests/SKILL.md` (order on conditions never on time, injected clocks, nothing shared or guessed, negatives read only after the opposite had its chance, a race tested by holding it open).
3. **Clean Architecture.** Dependencies point inward to the domain; adapters translate and hold no business rules; the `ostrel` binary is the only composition root. `just arch` enforces the crate rules. The only abstraction seams are the `Backend`, `Clock` and `KeyProvider` ports; a crate the dependency rules keep from `ostrel-backend` takes time as a narrow injected seam the composition root fills from the `Clock` port (`WarmupClock` in `ostrel-auth`, `Waits` in `ostrel-core`), never a second clock.
4. **SOLID and DRY.** Small single-purpose units, intention-revealing names, newtypes over primitives, typed errors, no flag arguments. Every rule or mapping has one home; extract look-alike code only on the third occurrence. Write as if Robert C. Martin and Martin Fowler review it. Details: `docs/CODESTYLE.md`.
5. **Comments only for what code cannot say**: a non-obvious invariant, a surprising decision's why, a workaround's reason — once, at the definition site, never repeated at call sites. Never restate code, narrate changes, or cite ephemeral references (spec § numbers, list positions, ADR/milestone numbers, line numbers); use stable names instead (`RESPONDER_LOST`, `ALO_REQUIRES_UNARY`, config keys). Conformance codes (`f28_…`) are allowed in conformance test names.
6. **Spec fidelity.** Names in the spec (crates, protos, config keys, metrics, paths, outcome and rule codes) are normative. Requirements without `[SD]` are product decisions: do not change them without the maintainer. Where the spec is silent or marked `[SD]` and you must choose, pick what never weakens a delivery, safety or security guarantee, and record it as an ADR (`docs/adr/template.md`). If a gap would weaken a guarantee, stop and ask.
7. **Backend adapters** never evaluate CEL, decide retries or compute timeouts; write the conformance test for a Backend method before implementing it.
8. **Keep docs true.** A change that alters what the spec, glossary or architecture docs describe updates them in the same change.
9. **Skills are documentation.** The top-level `skills/` directory is user-facing documentation shipped to users' coding agents. A change to configuration, the CLI, deployment artefacts, contract options, registry rules, SDK APIs or the edges reviews and updates the affected skill in the same change; `just ready` enforces the mechanical part (frontmatter validity and the version stamp). Contributor skills stay in `.opencode/skills/`.

## Commands

All work goes through `just` (CI runs the same recipes):

- `just ready` — the done-gate: format check, clippy `-D warnings`, architecture check, link check, account guard, shellcheck, tests, docs, dependency policy. **Done means `just ready` passes.**
- `just test`, `just test-crate <crate>`, `just conformance`, `just e2e` (Docker), `just fmt`, `just lint`, `just arch`.
- While iterating: `cargo nextest run -p <crate> <filter>`, and confirm that more than zero tests ran.

## Rust specifics

- Toolchain pinned in `rust-toolchain.toml`; lints in the root `Cargo.toml` (`[workspace.lints]`) and `clippy.toml`. Fix what a lint reports; a genuine exception is `#[expect(clippy::<lint>, reason = "…")]` on the narrowest item. `#[allow]` is denied.
- Lint tables, `clippy.toml`, `rustfmt.toml`, `rust-toolchain.toml`, `deny.toml`, `docs/architecture/dependency-rules.toml`, the agent hooks and `.rust-agent.env` change only with the maintainer's approval.
- Dependencies: add only when the work needs them, once in `[workspace.dependencies]`, permissive licences only (`deny.toml`), in crates the dependency rules allow; list every new dependency and why in the PR description for the maintainer's approval. Read the API of the version locked in `Cargo.lock` before calling it.
- Never edit, ignore or delete a test or assertion to make the gate pass; never assume a failure is pre-existing without checking a clean checkout.
- Hooks (`.agents/hooks/rust-agent-check.sh`, wired for OpenCode and Claude Code) format and check after each edit and run the gate when you finish; settings in `.rust-agent.env`.

## Git

Conventional Commits (`feat(core): …`, `test(backend): …`, `docs: …`). One branch and one PR per delivery — a work package, or a whole orchestrated delivery — whatever it covers; the maintainer reviews and merges. A change that defers something opens a GitHub issue labelled `deferred` in the same change ([`docs/DEFERRED.md`](docs/DEFERRED.md)); the change that does the work closes it. Never add AI attribution or session links to commits or PRs.
