# 0976. The Java responder opens its Sessions on a thread of their own, so that a shutdown ends the wait and a crash ends the responder

- Status: Accepted
- Date: 2026-12-20

## Context

The Rust drive loop `select!`s the opening of a Session against a shutdown and against the moment a responder that shut down stops waiting for its handlers; dropping the losing future cancels it. Java cannot cancel a blocking call by dropping it, and the actor is the one thread that takes events ([0973](0973-the-java-responder-is-one-actor-thread-per-responder-that-owns-its-state-and-is-told-everything-by-events.md)).

## Decision

- The opening of a Session (the token, then `Gateway.session`, which waits for the node under `sdk-session-open`) runs on a virtual thread that posts `Opened` to the actor's mailbox. The actor waits for that event, a `ShutdownRequested` it had not known of, or the `sdk-reconnect-deadline` timer. Either of the last two gives the opening up: with no attempt running the responder ends in order, with one it opens again, as Rust does. A Session that still arrives after its opening was given up is cancelled where it arrives, so none is left open.
- The bound of the opening is read inside `Gateway.session`, so a node that never answers surfaces as `RpcFailed.NO_NODE_ANSWERED`; the drive loop counts those, and only those, as unanswered openings that double the next bound up to the cap. The first frame of the Session is bounded by the same figure ([0974](0974-a-session-the-java-responder-opened-is-bounded-until-the-welcome-and-until-every-registered-and-says-which-did-not-arrive.md)).
- An opening that fails with anything that is not an rpc status (a defect, a failed assertion of a test) is posted as `Crashed` and ends the responder with it: the actor rethrows it, `ready()` and `ended()` fail with it, and nothing waits for a Session that will never come.
- `Responder#shutdown()` returns nothing, because a future it returned would be ignored by the callers that only ask. `ended()` tells when the responder stopped. `ready()` and `ended()` hand out a copy each call, so a program that cancels one changes nothing. `close()` drains and waits, and does not throw what ended the responder: `ended()` says it. `Serve#run()` drains when its thread is interrupted, waits for the drain, and returns with the interrupt still set.
- A capacity is an `int`; zero and negative are refused as Rust refuses zero (`a capacity of zero serves no invocation`, `a capacity of -3 serves no invocation`).

## Consequences

Every wait of the drive loop is a timer of the injected clock, so the tests move it by hand. One more virtual thread lives for as long as an opening takes, which is bounded by the opening's own bound.

What would change this: a transport whose opening is callback-based, which would post `Opened` itself and need no thread.
