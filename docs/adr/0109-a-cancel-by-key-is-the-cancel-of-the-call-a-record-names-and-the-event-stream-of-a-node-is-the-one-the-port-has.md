# 0109. A cancel by key is the cancel of the call a record names, and the event stream of a node is the one the port has

- Status: Accepted
- Date: 2026-12-05

## Context

[§17](../spec/17-cancellation-detach-attach.md) lets a caller that never received `Accepted` cancel by op, scope and idempotency key, [§14](../spec/14-idempotency-dedup.md) says what a scope is, and [ADR 0098](0098-dedup-records-are-claimed-by-admit-and-settled-by-the-call-that-owns-them.md) put the Dedup Record, `dedup_record` and the state of a record in the Backend. M1 left `CallSelector::IdempotencyKey` refused by both adapters, because no record existed. [ADR 0099](0099-what-the-first-milestones-calls-scenarios-pin-where-the-spec-says-two-things.md) and [ADR 0100](0100-what-the-cancel-attach-and-responder-scenarios-pin-where-the-spec-is-silent-or-a-node-did-not-follow-it.md) pin how a node cancels today: by call id, and the parties of a running call learn of it by polling.

[§22.4](../spec/22-clustering-reapers.md) has every node subscribe to `Node(self)` for the `CancelAttempt` of its local Sessions, and [§17.3](../spec/17-cancellation-detach-attach.md) makes that the fast path beside the heartbeat answer. The rows of the milestone said no port delivers that stream to a listener. It does: `subscribe`, `unsubscribe` and `notify` of the port already deliver every event of [§19.3](../spec/19-backend-abstraction.md) to a subscriber of its channel, and the Redis adapter reopens a dropped pub/sub connection and subscribes again. What was missing was a pin of what the stream carries for every cause that stops an attempt, and a listener in the node.

## Decision

**Cancel by key is `cancel` with the selector it already has.** `cancel(CallSelector::IdempotencyKey { op, scope, key }, request)` finds the call by the live Dedup Record of `(op, scope, key)`, as `dedup_record` finds it, and cancels it exactly as `cancel(CallSelector::CallId(..))` does: an unclaimed call completes `CANCELLED`, executed NO, a running one has its attempts stopped, a Broadcast is decided `CANCELLED`, and `Moved` says what moved. The Backend takes `scope` as the node computed it and only hashes it, as `admit` does. The lookup and the cancel are one step: the memory adapter holds its one lock across both and the Redis `cancel` script reads the record and cancels the call it names. No second method is needed, so the port has none.

**What each key answers.**

| The key | Answer | What changes |
|---|---|---|
| names a live `IN_FLIGHT` record | the answer of a cancel by the call's id | the same |
| names a live `COMPLETED` record whose call is kept | `Finished` with the call's outcome, `made: Replay` | nothing |
| is of another scope, another op, unknown, empty, expired, or an `IN_FLIGHT` record whose call is lost | `NotFound` | nothing |

A record is live by the rule of `dedup_record`: absent at its expiry, and an `IN_FLIGHT` record whose call record is gone is absent. A reason of more than 256 characters is `Invalid` before the key is looked up, so the answer to it never depends on the key.

**A repeat reports a replay while the record exists.** A cancel by key sent again, also after its answer was lost, finds the attempts stopping, the Broadcast decided or the call finished and reports `made: Replay` with nothing published again. One case differs: a cancel of an unclaimed call completes it `CANCELLED`, executed NO, and [§14.6](../spec/14-idempotency-dedup.md) releases the record of a call nothing executed, so the same cancel sent again finds no record and is `NotFound`. The call is `CANCELLED` all the same. The node reads `NotFound` after a resend as "possibly cancelled" and reads the call by the id it holds, which still answers the outcome as a replay. Keeping the record of a cancelled call to answer the repeat would make the same key attach to a call that never ran, which [§14.6](../spec/14-idempotency-dedup.md) forbids.

**The event stream is the port's own.** Nothing is added to the port for the node's listener. The pins that the stream is what a listener needs:

- Every cause that stops an attempt publishes one `CancelAttempt { attempt, reason }` on `Node(node_id)` of the node that holds the attempt now, with the attempt named by call, branch and attempt number: a cancel (the requester's reason), the call deadline (`DEADLINE`), an attempt timeout (`ATTEMPT_TIMEOUT`), a missed progress report (`PROGRESS_TIMEOUT`), a failure the core decides (the code of its outcome), a result of another attempt that wins (`SUPERSEDED`) and a Broadcast that decided (`COLLECT_SATISFIED`). Another node's subscription gets nothing. An attempt re-homed by a heartbeat is announced to its new node and not to the old.
- The events of one attempt arrive in the order they were published, so a cancel that replaces a timeout follows it; a cancel that finds the attempt stopping already publishes nothing.
- A subscriber that connects late or loses its connection or its notifications misses events, and that is allowed. The guarantee is the heartbeat answer: `progress` of a stopping attempt answers `CANCEL_REQUESTED` with the reason of the latest event, whether or not any event was delivered. A subscription may be handed a hint published just before it subscribed, which is harmless.
- `CallChanged` is published for every state a transition puts a call in (`QUEUED` by a dispatch, a retry's dispatch or a redelivery, `RUNNING` by a claim, `WAITING` by a wait, `BACKOFF` by a retry or an attempt that stops for one, `COMPLETED`), `Enqueued` for every invocation queued, in a group's queue and in the unassigned queue, and a Broadcast publishes both for its call and each of its branches.

[§19.3](../spec/19-backend-abstraction.md)'s list of events needs no new event; its sentence on what publishes them is made complete. Reading the stream and sending `CancelInvocation` are the node's, in M2-2 and M2-3.

**The layout stays 1.** Nothing a Backend stores changes: the Redis `cancel` script takes a kind and a name instead of a call id and replies with the call it cancelled, and a node of the previous script text keeps working beside it, each calling its own script.

## Consequences

A caller that never learned its call id can cancel by its key, and the core of M2-2 needs only to compute the scope. A cancel by key of an unclaimed call is `NotFound` on its second send, and the core must say so to its caller as "cancelled or never claimed": the Backend cannot tell them apart once the record is released.

The cancel script costs one more read of the record for a selection by key.

## Alternatives considered

A second method `cancel_by_key`: it duplicates the method's contract, and a second call to find the id would make the lookup and the cancel two steps with a call finishing, or its key being claimed anew, between them.

Keeping the record of a cancelled unclaimed call to answer a replay: [§14.6](../spec/14-idempotency-dedup.md) releases it, and an attach to a call that never ran would give the duplicate a cancelled result for a request nobody executed.

A new stream type for the node's listener: `EventStream` already ends only when the subscription is dropped, and the adapters keep their subscriptions across a lost connection.
