# 0707. A node that records a result wakes its own parties of the call as a hint beside the notification and the poll

- Status: Accepted
- Date: 2026-12-18

## Context

A caller attached on the node whose Responder completes its call learns of the `Final` through the Backend's `Call` notification, or at its next poll. The notification is a round trip the node pays to talk to itself ([M8](https://github.com/naharoo/ostrel/blob/6ec5b1dc6/docs/milestones/M8.md), decision 4), and a Backend that drops it leaves the party to the poll interval. The rules of [§3.4](../spec/03-architecture.md) (R3) keep the notification a hint and the poll the guarantee.

## Decision

One `LocalCallWakes` hub per node. A party that waits on a call (the `CallWatch` an `Attachments::watch` opens) registers a wake for it; `ResponderSessions::record_result`, after the Backend recorded the result, calls `completed(call_id)`, which wakes each party of that call on the node, and one about to wait finds the wake waiting for it. A result the Backend refused or could not record wakes no one. The wake only makes the party read the call, as a notification does; what it reads is the Backend's. The notification and the poll are untouched and still end every wait that no wake ended, including a result another node recorded.

A non-final result (a retry's) wakes the parties too: they read the call and wait again, the cost of a notification that would have woken them as well.

## Consequences

On one node the happy path no longer waits on the pub/sub notification for the caller, and the tests show it with the Backend silent (`a_node_that_completes_a_call_wakes_its_own_watch_though_the_backend_notifies_nothing`). A node that does not install the hub behaves as before.
