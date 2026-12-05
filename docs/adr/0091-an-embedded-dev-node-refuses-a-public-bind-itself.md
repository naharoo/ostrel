# 0091. An embedded dev node refuses a public bind itself

- Status: Accepted
- Date: 2026-12-05

## Context

[ADR 0086](0086-ostrel-dev-a-deliberate-hole-that-config-cannot-open.md) says a dev node refuses a bind that is not loopback by itself. [ADR 0089](0089-testkit-an-embedded-node-a-test-starts-and-drops.md) says that `DevSettings::on_free_ports` keeps the loopback hosts, "so a dev node still binds nothing else". Neither was true of the embedded start: the check ran only when settings were read from a file, and `DevSettings.config` is a public field that the testkit and the integration tests of `ostrel` set themselves. A program could start a fully permissive node on `0.0.0.0` through `dev_embedded`, and the node would not refuse it. What kept that from happening was the build graph (`ostrel` is `publish = false` and only the testkit and the end-to-end crate may name it), which is a guard on who may link the node and not the node refusing.

Every embedded node also leaks its Backend, its clock, its lease and its use cases (`Box::leak`), as a node that serves does, because the use cases borrow them for `'static`. A test that starts many nodes in one process leaks that many sets for the life of the process.

## Decision

- The loopback check runs in the start of every dev node, the embedded one included, before anything is bound: a bind that is not loopback ends the start with the same refusal as a config file's, naming every key that set one. The check in `DevSettings::from_file` stays, so the command line refuses before it prints a banner.
- `DevSettings.config` stays a public field. The testkit sets names and binds through it, and the node checks the result itself, so the field no longer has to be closed to be safe.
- ADR 0089's sentence about `on_free_ports` describes what that function does and nothing more: it keeps the hosts it was given. The refusal is the start's.
- ADR 0089 says that every wait of the testkit goes through `within`. Every wait of the testkit that a test does not bound itself goes through `within`; `CallLog::wait_for` is bounded by its caller by design.
- The leaked Backend, clock and use cases of an embedded node are an accepted cost. Taking them back needs the use cases to own what they borrow, which changes every one of their signatures and has nothing to do with what a test needs from a node. A test process is short-lived and starts a handful of nodes.

## Consequences

- No caller, whatever crate it is in, can serve the permissive dev auth on a public address through the embedded start.
- The containment scan of ADR 0086 reads `crates/ostrel/src` for the permissive constructors; the programmatic seam is now covered by the refusal of the start rather than by the scan, and a test pins that refusal for the embedded start.
- A process that starts nodes without end grows by one leaked set per node.
