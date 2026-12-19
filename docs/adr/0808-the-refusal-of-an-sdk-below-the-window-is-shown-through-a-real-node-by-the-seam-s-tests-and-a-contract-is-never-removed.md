# 0808. The refusal of an SDK below the window is shown through a real node by the seam's tests, and a contract is never removed

- Status: Accepted
- Date: 2026-12-19

## Context

The row of admission rejections the end-to-end suite cannot reach kept `SDK_UNSUPPORTED`: the nodes take the release from the binary's own version, 0.1.0, and nothing is below the window of that line. [ADR 0745](0745-an-embedded-node-judges-sdks-against-a-release-a-program-names.md) made the release an embedded node judges against settable by a program.

## Decision

- `crates/ostrel/tests/sdk_window.rs` is the scenario: a real embedded node serving a later line refuses an SDK of an earlier one by name (`a_node_serving_a_later_line_refuses_an_sdk_of_an_earlier_one_by_name`), serves the same SDK on the binary's own release and serves an SDK of the later line. It drives the gRPC listener of a node, as an SDK does; a process node of `ostrel-e2e` cannot be told a release, and a flag for it would be a test seam in the shipped binary.
- A revision that was removed has no scenario because a contract is never removed (`descriptor_hash` is for diagnostics only).
- The row is deleted.

## Consequences

The refusal is pinned by a test of a real node over a real transport. No seam is added to the binary.
