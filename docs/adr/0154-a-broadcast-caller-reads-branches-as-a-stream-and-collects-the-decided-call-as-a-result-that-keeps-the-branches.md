# 0154. A Broadcast caller reads branches from a handle that yields each once and collects the decided call from its final frame

- Status: Accepted
- Date: 2026-12-08

## Context

A node sends a caller that lists `broadcast` one `branch` frame per branch and then `Final`, which lists every branch; a re-attached stream gets the branches again from the start ([ADR 0144](0144-a-caller-is-sent-one-branch-frame-for-every-branch-of-a-broadcast-and-then-the-final-frame.md)). [§30.5](../spec/30-sdks-codegen.md) names a stream of branch results and `collect()` and no more of their shape.

## Decision

- `Client::start_broadcast` answers a `BroadcastHandle`; `Client::broadcast` waits for the decision. `broadcast` joins the capabilities every rpc lists.
- `next_branch()` yields a branch as its frame arrives and `None` once the call is decided or cannot be followed. A branch whose group was yielded already is dropped, so a re-attach never yields one twice.
- `collect()` answers `Collected`: the outcome of the call and the branches `Final` lists, in the order of the dispatch. A call that ended with no decision (a broken stream that cannot be re-attached, a refusal) collects its failure and no branch. It does not fail as a `Result`, because a Broadcast's outcome is data beside its branches.
- `Final` and the frames must agree. A branch `Final` lists that no frame carried (`BranchMissingFromFinal`), a frame `Final` does not list (`BranchNotInFinal`), one listed with another outcome or payload (`BranchDiffersFromFinal`), and a branch without an outcome (`BranchWithoutOutcome`) are protocol violations, so the call ends as such and nothing from `Final` is trusted.
- A `branch` frame, or a `Final` that lists branches, on a call that was not made as a Broadcast is the unexpected frame it is today. A frame after `Final` is never read.
- The generated stub of a Broadcast op has `branches()` (the handle with typed branches) and `collect()` (typed outcome and branches), and no `IntoFuture`.

## Consequences

A caller can act on the first branch before the call is decided. The comparison costs a pass over the branches at the end. The spec's `collect().await?` becomes `collect().await` with the outcome inside.
