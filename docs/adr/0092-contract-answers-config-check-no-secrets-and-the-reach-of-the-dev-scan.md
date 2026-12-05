# 0092. Contract answers, `config check --no-secrets` and the reach of the dev containment scan

- Status: Accepted
- Date: 2026-12-05

## Context

Three claims of the binary's ADRs did not hold, or were never written down:

- [ADR 0082](0082-the-binary-and-what-a-node-does-to-start-and-to-stop.md) says `ostrel contract check|push`
  prints what the cluster made of the contract, but not what counts as the cluster saying so. The guard
  treated any answer that was not an error status as an acceptance, so a `2xx` with `ok: false`, or without
  an `ok`, printed `: ` and exited `0`. The CLI talks to whatever cluster, version or proxy the URL names. The
  warnings of a cluster and of an offline check were dropped.
- `config check --no-secrets` ships, and [§7](../spec/07-configuration.md) names it, but
  [§5](../spec/05-binary-subcommands.md) and ADR 0082 do not: ADR 0082 says `config check` "resolves the
  secret references" and never says it can be told not to.
- [ADR 0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md) says the permissive constructors are
  "named only under `crates/ostrel/src/dev`, which a test scans for". The scan read `crates/ostrel/src` alone,
  although the constructors are public in `ostrel-auth` and `ostrel-config` and callable from every crate, and
  the embedded dev node of [ADR 0089](0089-testkit-an-embedded-node-a-test-starts-and-drops.md) is now a
  programmatic entry point that no scan names.

## Decision

**A contract answer is an acceptance only when it says so.** The answer must carry `ok: true`, a success
status and a non-empty `content_hash`. An answer that reports problems and does not say `ok: true` is
reported as those problems, whatever its status. Everything else, including an `ok: true` with an error
status, is `Unexpected` and prints the status and the body, and the command exits `1`. Rejecting the
contradictory shapes costs nothing against a cluster that behaves, and a rejected contract must never look
accepted.

**Warnings go to stderr, the answer to stdout.** Each warning of a cluster or of an offline check is one line
`warning: <path>: <code>: <message>` on the error stream, before the answer. The output stream stays the one
line a script reads, and a warning never changes the exit code.

**`config check --no-secrets` skips resolving the secret references and nothing else.** The structural rules,
the expressions and the cluster Op Policy still run. It exists so that a pipeline that has no secrets, such
as CI before a ConfigMap is applied, can validate the file; a node's own startup always resolves them. The
flag is added to the `config check` row of [§5](../spec/05-binary-subcommands.md).

**The dev containment scan reads every crate.** The permissive constructors may be named in their defining
modules, under `crates/ostrel/src/dev` and in test code (`_test.rs`, `test_support`); the embedded dev node's
entry point (`dev_embedded`, the `node::embedding` module) may be named only inside `ostrel` and
`ostrel-testkit`. The scan checks names in source text, so it stops a call from being written, not a call made
through a re-export under another name; the dependency rules still decide which crates may link `ostrel`.

## Consequences

- A malformed or hostile answer fails the command loudly, and a script that parsed stdout keeps parsing it.
- A new crate that calls a permissive constructor, or embeds the dev node, fails a test in `ostrel` instead of
  passing unnoticed.
- The scan is a textual check; a crate that re-exported a permissive constructor under another name would not
  be caught by it.
