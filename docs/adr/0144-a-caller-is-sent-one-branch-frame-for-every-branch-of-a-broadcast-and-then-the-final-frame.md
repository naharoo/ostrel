# 0144. A caller is sent one `branch` frame for every branch of a Broadcast, and then the `Final` frame

- Status: Accepted
- Date: 2026-12-07

## Context

A caller of a Broadcast that lists the `broadcast` capability is sent one `BranchResult` frame per branch, then `Final` with every branch ([§15.5](../spec/15-broadcast.md), [§23.2](../spec/23-edge-grpc.md)). [ADR 0143](0143-the-backend-reads-the-results-of-a-broadcasts-branches-as-they-stand-and-announces-the-end-of-each-branch.md) gave the node the read of the branches that ended, the decided snapshot after a decision, and the notification of each end and of the decision.

A first reading sent a frame only for a branch that ended before the decision, so the branch that decided and the branches the decision cancelled reached the caller in `Final` only. The acceptance sentence of the milestone is that a caller gets one `BranchResult` per branch and then `Final`, and §15.5 says one frame per branch: the maintainer chose that reading, which this ADR records.

`Attachment` is cloned for every poll, so a record of what a stream was given cannot live in it.

## Decision

- **A caller that lists `broadcast` is sent exactly one `branch` frame for every branch `Final` carries, and then `Final`.** A branch that ends while the call runs is sent as it ends. Once the outcome is decided, every branch of the decided snapshot not yet given on this stream is sent, in the order of the dispatch, with the outcome and payload the snapshot has for it (a stopping branch with the outcome the decision fixed), immediately before `Final`. Never a group twice; nothing after `Final`; a Broadcast with no branch gets `Final` alone. A caller without `broadcast` is sent `Final` alone, as before.
- **The frames of the answer and `Final` come from one read.** The frames owed at the answer are the branches of the `Finished` value `Final` is built from that the stream was not given, so a frame always equals the entry of its group in `Final` and no second read can differ. A frame sent before the decision is the ended branch the snapshot later keeps: a branch's outcome and response never change once it ended.
- **One wake costs at most one Backend read more than before.** `Attachments::poll_with_branches` reads the branches first, naming the groups already given, and then the call once, which the poll itself uses. A call that is not a Broadcast costs the one read of the call, as it always did. A keepalive or a client frame reads nothing new: it is a wake like any other. Whether the call is a Broadcast is known without a read: the attachment of the caller is built from the admission's dispatch plan, and an `Attach` from the record the attach already read. A call joined through an idempotency key takes the dispatch of the op's current policy; a call whose op changed its dispatch between two revisions is the residual case, in which the caller is sent `Final` alone with its branches.
- **Reading order.** The branches are read before the call. While the call reads as running, the ended branches not yet given are sent. A decision that lands between the two reads makes the call read as decided, and then the earlier list is dropped for the branches of the decided snapshot. A decided Broadcast always answers at once, so a list read before a decision is never sent after one.
- **No frame in a wake that ends by a give-up or a refusal.** A party past its own deadline is answered `DEADLINE_EXCEEDED` and one the call refuses gets the refusal, in a `Final` that carries no branch and that no frame of its wake precedes. Frames sent on earlier wakes, while the call ran, stay sent. So the groups of the frames of a stream are a subset of what its `Final` carries whenever that `Final` carries branches.
- **Which branches a stream was given is owned by the loop of the stream**, as a set of groups passed to each wake; a group is added once its frame was sent, and a frame that cannot be sent ends the stream with nothing further read or sent. A stream that moves to another node, or attaches again, starts with an empty set and is sent every branch the call has at that point.
- **`Attach` to a call that already finished** sends every branch of its `Final`, in order, and then `Final`, to a caller that lists `broadcast`.
- A failed read of the branches or of the call ends the stream as a failed poll does: a `Final` frame of the refusal.

## Consequences

A caller sees each branch once, as it ends or at the decision, and `Final` after the last of them. A caller of a Broadcast reads one more thing from the Backend on each wake; a caller of a unicast call reads nothing more. The read names the groups the caller was already sent ([ADR 0143](0143-the-backend-reads-the-results-of-a-broadcasts-branches-as-they-stand-and-announces-the-end-of-each-branch.md)), so each response is read once; what remains is one small read per wake, which [M2-4 measures](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md).

## Alternatives considered

- Sending the branches the decision cancelled in `Final` only: rejected by the maintainer; the caller would have two ways to learn a branch.
- A shared set inside `Attachment`: rejected as above.
- A read of the branches that returns only those after the one last given: the port has no such form.
