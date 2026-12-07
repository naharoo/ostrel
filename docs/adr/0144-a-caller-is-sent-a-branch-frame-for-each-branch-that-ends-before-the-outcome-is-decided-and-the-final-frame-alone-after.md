# 0144. A caller is sent a `branch` frame for each branch that ends before the outcome is decided, and the `Final` frame alone after

- Status: Accepted
- Date: 2026-12-07

## Context

A caller of a Broadcast that lists the `broadcast` capability is sent one `BranchResult` frame per branch as it becomes terminal, "while the call is not done", then `Final` with every branch ([§15.5](../spec/15-broadcast.md), [§23.2](../spec/23-edge-grpc.md)). [ADR 0143](0143-the-backend-reads-the-results-of-a-broadcasts-branches-as-they-stand-and-announces-the-end-of-each-branch.md) gave the node the read of the branches that ended and the notification of each end.

Two things were left open: when a branch frame is still due, and where the record of what a stream was given lives.

A decision of the collect (`FIRST_OK` met, `QUORUM` reached or unreachable, a cancel, the deadline) fixes the call's outcome and the snapshot of its branches at once. The branches still running are then recorded as the outcome they take when their attempts end (`CANCELLED/COLLECT_SATISFIED` for the collect), so the read of the branches after the decision reports branches that have not ended.

`Attachment` is cloned for every poll, so a record held in it would be lost.

## Decision

- **A branch frame is for a branch that became terminal before the call-level outcome was decided.** From the decision on, `Final` follows and nothing else: the branches the decision cancelled, and the branch that decided, are in `Final.branches` and are not also sent as frames. A caller that attaches to a call already decided, or already completed, is answered `Final` alone.
- **Reading order.** The node reads the branches first and the call after, and reports nothing when the call it reads is decided or completed. A branch that is reported was therefore read while the call had decided nothing; a decision that lands between the two reads makes the call read as decided and drops the branches, which `Final` carries. The other order could report a branch the decision fixed after it.
- **Which branches a stream was given is owned by the loop of the stream**, as a set of groups passed to each read; the core reports the ended branches that are not in it, and the loop adds each group it sends. It is not kept in `Attachment`: a set that survives the clone would be shared mutable state of a value the node compares and copies, and the loop is the one place that already sends the frames and knows which went out. The edge sends a group only once even if the core reports it again. A stream that moves to another node, or attaches again, starts with an empty set and is sent the ended branches again, in the order of the dispatch, which is what a late attacher gets.
- A caller that does not list `broadcast` is sent `Final` alone and its branches are not read.
- A failed read of the branches or of the call ends the stream as a failed poll does: a `Final` frame of the refusal.
- No new poll: the read happens once for each wake of the stream (the watch of the call and the existing poll), and the notification of ADR 0143 is what wakes it when a branch ends.

## Consequences

A caller sees each branch as it ends and `Final` after it. The read of the ended branches adds one Backend read of the branches and one of the call to each wake of a stream of a caller that lists `broadcast`, and none for any other caller.

A branch that ended in the instant before the decision, and was not yet read, is in `Final` only.

## Alternatives considered

- Sending the branches the decision cancelled as frames before `Final`: they have not ended, and §15.5 limits the frames to the time before the call is done.
- A shared set inside `Attachment`: rejected as above.
