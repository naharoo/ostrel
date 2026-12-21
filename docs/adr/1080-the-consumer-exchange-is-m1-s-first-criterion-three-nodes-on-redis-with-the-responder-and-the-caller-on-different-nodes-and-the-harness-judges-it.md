# 1080. The consumer exchange is M1's first criterion: three nodes on Redis, the responder and the caller on different nodes, and the harness judges it

- Status: Accepted
- Date: 2026-12-21

## Context

[M1's first acceptance criterion](../milestones/M1.md) is a caller reaching a responder through three nodes on Redis; its test is `a_caller_on_one_node_reaches_a_responder_on_another_node_through_redis` in `crates/ostrel-e2e/tests/e2e/acceptance.rs`. No consumer of any language ever made that call from an installed package: the four install harnesses resolve, install and import, so a missing runtime dependency, an entry point that exports types and no runtime, or a stub that does not match the installed runtime reached the first user.

## Decision

A consumer harness runs the exchange of that test with the consumer's code on both sides, and nothing weaker passes for it:

- `ostrel-e2e-consumer-exchange` starts Redis and **three** nodes through the `Cluster` of `ostrel-e2e` (so the topology is the test's own), pushes the contract of the consumer to every node, starts the consumer's **responder** on the second node and runs its **caller** against the first. One node, an in-memory Backend, or a caller and a responder in one process is not the criterion.
- The harness judges the exchange and does not take the consumer's word for it: the caller must print the reply that the request decides (a string outside ASCII reversed, a signed sum, bytes of every kind reversed, which a stub that encodes or decodes any field wrongly changes), the responder must have printed that it handled the same request exactly once, and Redis must hold a call record, which only an admitted call writes.
- A consumer that imports its package and calls nothing is refused with `the consumer made no call: its caller printed no `reply` line and its responder handled nothing`.
- The node is `OSTREL_BIN`, else the image of `OSTREL_IMAGE` (its static binary is copied out of a container that runs it once for its version, so the nodes are processes of the harness as they are in every end-to-end test), else `ghcr.io/naharoo/ostrel:<version>`, as [ADR 0903](0903-a-test-kit-takes-its-node-from-ostrel-image-or-ostrel-bin-and-the-released-image-is-tested-after-the-tag.md) settles. A node that cannot be had says which of the three it tried and never falls back to another.

The consumer and the harness speak one command line, so that a consumer of any language is an executable: `describe <file>` writes the contract's descriptor set, `respond --endpoint --client-id --secret --group` prints `ready` once the node holds its registration and `handled <text>` for each call, `call --endpoint --client-id --secret --text --numbers --blob-hex` prints `reply reversed=… sum=… blob=… by=<SDK name>`.

## Consequences

Every later language is a consumer behind the same three commands; the nodes, Redis, the contract, the request and the verdict are written once. The nodes are the repository's, not under test; the packages are. The responder's `handled` lines are read once the responder has ended, never on a timer: the harness waits for the first `handled` line after the caller's reply, then sends the responder `SIGTERM`, waits until the process has ended and its streams are drained, and only then counts. A second execution of the operation belongs to no reply, so it can surface after the first line was counted; the count is therefore read at a condition (the end of the responder) and not after a pause. The fence the acceptance tests use (`ResponderProcess::exactly`) is not available, because the consumer protocol never reads a responder's standard input; process end is the fence this protocol has. A duplicate that happens only after the responder ended is outside what any reading of its output can show.
