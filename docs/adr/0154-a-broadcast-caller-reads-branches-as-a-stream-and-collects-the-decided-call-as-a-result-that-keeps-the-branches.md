# 0154. A Broadcast caller reads branches as a stream and collects the decided call as a result that keeps the branches

- Status: Accepted
- Date: 2026-12-08

## Context

A node sends a caller that lists `broadcast` one `branch` frame per branch and then `Final`; a re-attached stream gets the branches again from the start ([ADR 0144](0144-a-caller-is-sent-one-branch-frame-for-every-branch-of-a-broadcast-and-then-the-final-frame.md)). [§30.5](../spec/30-sdks-codegen.md) is normative on the caller's shape: `branches()` is a stream of branch results and `collect().await?` is a `Result`. It leaves open only what the `Err` of `collect()` carries.

## Decision

- `branches()` of a generated Broadcast call answers a stream of typed branches (`ostrel_sdk::Stream`, the `futures-core` trait the SDK already depends on), ending when the call is decided or cannot be followed. A branch whose group was yielded already is dropped, so a re-attach never yields one twice; a group twice on one stream, or a repeat that differs from what was yielded, is a protocol violation.
- `collect().await` is a `Result`. `Ok` is the generated `<Op>Collected`: the response the call was decided with (field and accessor `outcome`, the decoded response itself, never a `Result`) and every branch the decision lists, in the order of the dispatch (`branches`). `Err` is the call's error (the `?` of the spec) **and the branches received**: whatever a caller was sent is never lost with the call. The error implements `std::error::Error`, with the call's error as its source.
- The SDK handle beneath the stream keeps `next_branch()` and `collect()`; its `Collected` carries the outcome of the call as data beside its branches, and the generated stub turns it into the `Result`.
- `Final` and the frames agree as [ADR 0144](0144-a-caller-is-sent-one-branch-frame-for-every-branch-of-a-broadcast-and-then-the-final-frame.md) says: the frames received are a subset of the branches `Final` lists; a `Final` that lists no branch is the call's own outcome and the branches received stay with the caller. Frames that disagree with `Final`, and a branch without an outcome, are protocol violations, and the call ends as such with the branches received.
- Only the streams read for branches (`start_broadcast`, `broadcast`, `attach_broadcast`) list the `broadcast` capability; any other caller is sent `Final` alone, which still lists the branches. A call handle that is not a Broadcast's completes with the outcome of the call and leaves the listed branches unread, which it cannot carry; a `branch` frame it was never asked for is the unexpected frame it is.

## Alternatives considered

An infallible `collect()` answering a value with the outcome as data (`Collected { outcome: Result<..>, branches }`) loses nothing, but it is not the shape the spec names, which the maintainer owns; the spec's `Result` stands, and `Err` carrying the branches gives what the alternative gave.

## Consequences

A caller can act on the first branch before the call is decided, and `collect().await?` composes with `?` as every other call does. A caller that needs the branches of a failed call reads them from the error.
