# 0911. The polyglot end-to-end module fails where a toolchain is missing in continuous integration and is opt-in by an environment variable elsewhere

- Status: Accepted
- Date: 2026-12-19

## Context

M9's matrix starts a caller or a responder of each language as a fixture process and drives them through nodes on Redis. A scenario that needs Java, Node and Python needs those toolchains on the machine. [`docs/TESTING.md`](../TESTING.md) says a test that needs Docker fails when the daemon is unreachable and never skips; the one exception is the scenarios against a real Keycloak, opt-in by environment variable ([ADR 0782](0782-the-scenarios-against-a-real-keycloak-are-opt-in-sign-in-by-the-password-grant-and-the-published-key-set-alone-decides.md)). A matrix that skips silently where a toolchain is missing is a matrix nobody runs.

## Decision

The scenarios live in `ostrel-e2e` as a module `polyglot`, built on the cluster and the Redis the other scenarios use. They run only against **built fixtures**: each language's fixture is built by its own gate (`just ready-<lang>` builds it) and its location is given by an environment variable. Where the continuous integration runs them (`CI` is set), a missing toolchain or a missing fixture **fails** the scenario naming what is missing. Where `CI` is not set, a scenario runs only if `OSTREL_E2E_POLYGLOT=1` is set and otherwise says so on stderr and ends, as the Keycloak scenarios do; with it set a missing fixture fails.

## Consequences

The matrix cannot rot unseen in CI, and a developer without three toolchains runs the Rust suite without them. This inverts the Keycloak exception: there the default is skip, here the default is skip locally and fail in CI.
