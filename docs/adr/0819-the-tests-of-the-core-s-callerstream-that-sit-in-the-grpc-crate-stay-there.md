# 0819. The tests of the core's CallerStream that sit in the gRPC crate stay there

- Status: Accepted
- Date: 2026-12-19

## Context

The core's own `caller_stream_test.rs` drives the type through a closure double of `CallUseCases` (the take of an item, a half close and credits, a refused write, a grant the Backend failed and its repeat, `drain` and `forward` in order and when the caller is gone, a gap asked once and again when the Backend did not take it, `end_interrupted`). About fifty tests remain in `ostrel-edge-grpc/src/gateway/caller_stream_test.rs`: some pin the gRPC edge's wiring through `Invoke` (the status a refused write ends the stream with, the slot a failed stream gives back, a cancel after a detach), the rest drive a rule of the core type that the core tests do not reach (the item judge, the one-at-a-time order of writes, the forwarding of items and credits by wake and by poll, the final frame after a drain).

## Decision

- They stay. Every one runs and fails if its rule is deleted; the only thing the location costs is that a rule of the core type is shown through its one listener, and the type has no second listener. A move would rewrite fifty tests against a double for no change in what they show.
- A rule added to `CallerStream` is tested in the core against the double; the gRPC-crate tests are not extended with new core rules. The row is deleted.

## Consequences

Core rules are tested through one of their listeners. No behaviour goes untested.
