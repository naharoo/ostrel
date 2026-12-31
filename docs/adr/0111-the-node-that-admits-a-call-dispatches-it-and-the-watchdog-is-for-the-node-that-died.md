# 0111. The node that admits a call dispatches it, and the watchdog is for the node that died

- Status: Accepted. Amends [0089](0089-testkit-an-embedded-node-a-test-starts-and-drops.md)
- Date: 2026-12-05

## Context

[§11.1](../spec/11-call-lifecycle.md) step 11 and [§11.5](../spec/11-call-lifecycle.md) have the admitting node run the dispatch algorithm as soon as `admit` succeeds, and keep the `Dispatch` watchdog for a call whose node died or stalled before it did. The core built only the watchdog: a call waited `housekeeping.dispatch_grace` before a responder saw it, and every scenario that queued a call waited that long too. [ADR 0089](0089-testkit-an-embedded-node-a-test-starts-and-drops.md) says a node dispatches a call a dispatch grace after admitting it, which was true of the core and is not any more.

## Decision

**One dispatch decision, run from two places.** `AdmissionPipeline::admit` runs the `Dispatcher` the reaper of the `Dispatch` entry runs, on the call it has just admitted, after the admission is measured and before the caller is told it is accepted. The group selection, the pre-claim outcomes and the queue expiry are in the `Dispatcher` and nowhere else.

**A dispatch that fails never fails the call.** The call is admitted, so the caller is still accepted. When the dispatch finds the call has moved on (`Stale`) nothing more happens. When it fails (a membership the node cannot read, a dispatch the Backend never applied, a record the core cannot dispatch) the node logs a warning and leaves the call `ADMITTED` with its watchdog entry, and a reaper on any node dispatches it within `dispatch_grace` and a reaper interval. The node does not try again itself.

**An admit that replays still dispatches.** The node dispatches a call whose `admit` was answered `Admitted`, whether the answer was a first or a replayed one: a replay means an earlier attempt of the same `call_id` took effect and left the call `ADMITTED`, and a dispatch the call has already had is `Stale`, which changes nothing. A call that was rejected, throttled or conflicted has no call to dispatch.

**Two parties that dispatch at once make one invocation.** The Backend's `dispatch` is precondition-checked against `ADMITTED` and removes the watchdog entry with the transition, so of a node and a reaper racing for one call exactly one `dispatch` is applied and the other answers `Stale`. The conformance suite pins the precondition of a unicast `dispatch` (F116) and, for the racing form, the Broadcast dispatch (F177); the core tests pin that neither the node after the reaper nor the reaper after the node starts a second invocation.

**The group draw is `Sync`.** The `Dispatcher` is now built inside an admission, which runs on any thread of the runtime, so `GroupDraw` takes a `Sync` function. The reaper loops stay on the node's own task as before.

## Consequences

A call reaches its responder in the time of one Backend round trip, not one dispatch grace. A call nobody serves ends `NO_RESPONDERS` as soon as it is admitted. A scenario that starts a responder and calls right away is refused for want of it until the responder's registrations are accepted; [`Serve` gives no signal for that](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md) and the scenarios ask an op of the responder until it answers.

A node that dies between its `admit` and its `dispatch` is not a window any client can order: the dispatch follows the admit within one task, so the end-to-end suite asserts what a client can order (a call whose node died right after accepting it runs once and ends `OK`) and the watchdog is pinned by the core tests of a dispatch that fails after the admission.

`drive::advancing` of the testkit still moves the clock of an embedded node, which a deadline and a lease need; it is no longer what lets a dispatch happen.

## Alternatives considered

- **Dispatching in the use case of the edge, after `Accepted` is written.** Rejected: the edge would hold a second path to the Backend, and a refused call would be answered after its acceptance.
- **A `Dispatcher` handed to the pipeline by the composition root.** Rejected: the pipeline already holds every part it needs and a constructor argument would change every caller for no gain.
