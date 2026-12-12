# 0251. A stream that ends is ended by the Backend, and both sides are told by the paths a stop already takes

- Status: Accepted
- Date: 2026-12-12

## Context

[ADR 0242](0242-the-backend-ends-a-stream-idle-or-interrupted-as-a-call-ending-with-a-reason-and-the-idle-end-is-stale-once-an-item-moved-its-entry.md) makes the Backend end a streaming call idle (`DEADLINE_EXCEEDED`, `IDLE_TIMEOUT`) or interrupted (`STREAM_INTERRUPTED`) as the end of a call by a failure: a call with no live attempt completes at once, a running one keeps running with the outcome pending while its attempt is told to stop for `IDLE_TIMEOUT` or `STREAM_INTERRUPTED`, and the call completes when the attempt ends. [ADR 0241](0241-the-backend-names-the-streaming-calls-of-a-node-and-a-call-leaves-every-node-in-the-step-that-ends-it.md) names the streaming calls of a node. Nothing calls either resolve: the reaper of `StreamIdle` does not run, and the handler of a lost node leaves its streams alone, so an abandoned stream ends at its deadline and tells nobody sooner. The ends §16.7 lists besides the idle timeout and the interruption already have a mechanism for unary calls: a caller's `Cancel` and the call deadline stop the attempt (`CancelAttempt`, the stop notice, `CancelInvocation`), and the caller reads the call's `Final`. `StreamEnd` ([§23.2](../spec/23-edge-grpc.md)) is a frame of the protocol that no node sends.

## Decision

1. **The core decides that a stream ends; the Backend applies it.** The `StreamIdle` reaper is one of the reapers every node runs. Its handler resolves the call with `StreamIdle` and `Final`: applied, the transition removes the entry; stale, the call has ended, is ending, or an item moved the entry after the claim, and the entry is acknowledged. A handler that fails leaves its entry claimed and it comes due again.
2. **A lost node interrupts its streams.** The handler of `NodeLease` reads `streaming_calls_of` the node and resolves each with `StreamInterrupted` and `Final`; a stale answer (the call ended meanwhile) is ignored. It acknowledges the lease entry only after every call was resolved or found stale, so that a Backend failure part way leaves the entry to come due again; the resolve is idempotent. A node that drains reads the same list for itself (decision 6).
3. **The Responder is told by the stop it already gets, and `StreamEnd` follows it.** The attempt of an ended stream is stopped by the Backend with a reason; the Session of its Responder writes `CancelInvocation` for it as for any stop. For an attempt whose stream the Session holds it then also writes `StreamEnd{ref, outcome}`, where the outcome is read from the stop reason: `IDLE_TIMEOUT` is `DEADLINE_EXCEEDED` with detail code `IDLE_TIMEOUT`, `STREAM_INTERRUPTED` is `STREAM_INTERRUPTED`, `DEADLINE` is `DEADLINE_EXCEEDED`, `CALLER_DETACHED` is `CANCELLED` with detail code `CALLER_DETACHED`, and any other reason, a caller's cancel, is `CANCELLED`. So idle, interruption, the deadline, a cancel and a detach all reach the Responder through one place, with the outcome the call will end with.
4. **`StreamEnd` is written after the last frame of its stream and nothing of the stream follows it.** When the Session tells a stop for a stream it holds, it begins no further pass or write for that stream and drops its parked frames; once the steps of the stream that were in flight are booked and their frames written, it writes the `StreamEnd`. A `Result` the Responder reports afterwards is recorded as any result is: the attempt stopped, the Backend decides what the call is.
5. **The caller is told by the call.** The call completes with its pending outcome when the attempt ends (the Responder's cancel acknowledgement, its lease, or the stop grace), or at once when it had no live attempt, and the caller's `Invoke` conversation writes `Final` as it does for every call, after it has forwarded the items still in `down`. Nothing new is sent to a caller for these ends.
6. **A draining node ends its streams after `node.stream_drain_grace`**, and a Session that drops interrupts the streams it carried, immediately: each of them is a resolve of `StreamInterrupted` for a call this node holds, decided by this node, and then told by decisions 3 and 5.
7. **Cancellation, detach and deadline need no new path.** A cancel and the deadline are stops already; a caller that detaches from, or closes the `Invoke` of, a streaming call cancels it with reason `CALLER_DETACHED` ([ADR 0034](0034-stream-caller-disconnect-cancels.md)) and decision 3 tells the Responder.
8. **A stream step's Backend failure ends that stream, not the Session.** A step of a stream the Backend refuses or fails (an append, a grant) resolves the call `StreamInterrupted` and is told by decisions 3 and 5; the Session lives. This replaces failing the Session for a Backend failure of a stream step; a violation of the Responder (an item past its grant, out of order) still fails the Session with what it did.

## Consequences

- Every end of a stream is the end of a call: the Backend's transition decides it once, any number of nodes may ask, and what each party is told is read from the call.
- A Responder whose Session is gone cannot be told `StreamEnd`; the call completes by the lease of its attempt, as a unary call does.
- The ends of a stream that a node observes locally are as prompt as its own observation; the ends it does not observe wait for the `NodeLease` entry, `lease_ttl` and a reaper interval after the death.
- A stream that is idle is ended by the first reaper of any node that claims its entry; a call whose stream is idle while a pass runs races the append that moves the entry, which the Backend resolves ([ADR 0242](0242-the-backend-ends-a-stream-idle-or-interrupted-as-a-call-ending-with-a-reason-and-the-idle-end-is-stale-once-an-item-moved-its-entry.md) decision 4).

## Alternatives considered

- *`StreamEnd` instead of `CancelInvocation` for a stream.* The cancel acknowledgement is what ends the attempt promptly; without it every stream end would wait for a lease.
- *The caller is sent a frame of its own for an end.* `Final` carries the outcome, and §23.3 says it is always the last frame.
- *The reaper writes `StreamEnd`.* A node that is not the Responder's has no Session to write to; the stop notice reaches the node that has.
