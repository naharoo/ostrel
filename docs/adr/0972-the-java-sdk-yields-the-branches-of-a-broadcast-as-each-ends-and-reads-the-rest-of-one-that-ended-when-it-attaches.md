# 0972. The Java SDK yields the branches of a Broadcast as each ends, and reads the rest of one that ended when it attaches

- Status: Accepted
- Date: 2026-12-20

## Context

A Broadcast ends in a final frame that may list its branches, after branch frames that arrive as each group ends. The Java SDK mirrors the Rust SDK: a caller reads branches as they end, collects the whole, or attaches to a Broadcast started elsewhere. The spec leaves open what is yielded when the final lists a branch that no frame carried, what a re-attached stream that carries a branch again means, and what a branch means when the caller follows only the result.

## Decision

- A final that lists branches decides the call; a final that lists none completes it. The branches yielded are the ones received, then those listed only in the final.
- A group seen twice on one stream breaks the protocol (`BranchRepeated`). A group a re-attached stream carries again with the same result is yielded once; with another result it breaks the protocol (`BranchChanged`).
- A decision whose list lacks a branch received (`BranchNotInFinal`), differs from one received (`BranchDiffersFromFinal`), or lists a branch with no outcome (`BranchWithoutOutcome`) breaks the protocol, and the branches received before it are kept.
- A branch frame sent to a caller that follows only the result is an unexpected frame; before the call was accepted it is a frame before acceptance.
- Attaching to a Broadcast that ended reads the rest of it: the branches the final lists, and the outcome. Its call id is absent when there is none to name.
- A Broadcast whose final was too large ends `RESPONDER_FAILED`/`PAYLOAD_TOO_LARGE` and keeps every branch.
- `Branches.collect` always returns the branches; `Collected.response` throws the outcome's failure.

## Consequences

A caller never loses a branch the node reported, whatever way the call ended. A node that sends an inconsistent decision is reported by name, and the call fails as interrupted rather than yielding a guess.
