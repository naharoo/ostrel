# 0539. Every channel has a connect timeout and one attempt to re-attach or to open a session has a bound of its own

- Status: Accepted. Amended by [0548](0548-a-responders-attempt-to-open-a-session-is-given-up-after-two-seconds-then-four-eight-and-ten-because-a-connection-nobody-answers-never-recovers-by-waiting.md); [0627](0627-the-bounds-of-a-client-are-settings-and-a-first-rpc-a-node-does-not-answer-is-bounded.md); [0639](0639-the-sdk-owns-the-connection-under-its-generated-client.md)
- Date: 2026-12-15

## Context

A call's whole remaining deadline was the only bound of one re-attach, and a channel had no timeout on connecting: a connection to a node whose SYN is never answered waits for the system's own timeout (minutes), and with a lazy shared channel it holds every rpc of the client while it waits. A Responder's session open was unbounded too.

## Decision

Two constants of the SDK, both 10 s, not settings: the system has the same precedent in the token request's bound, no operator has asked for another value, and a setting is public API that cannot be taken back.

- `CONNECT_TIMEOUT`: every channel (shared and fresh, the one a certificate reload builds as well) fails an attempt to connect after it. The rpc that was waiting on it fails `UNAVAILABLE`, which each path that connects already treats as transient: the first `Invoke` of a call (a keyed call is submitted again on a connection of its own; an unkeyed one ends `UNAVAILABLE` before it was accepted, as the specification says), the `Invoke` of a stream, `Attach`, `Cancel`, `GetCall` and a Responder's `Session`.
- `ATTEMPT_TIMEOUT`: one attempt to open an `Attach` stream on an accepted call, and one attempt to open a Responder's `Session`, ends after it (or after what is left of the call's deadline, if less, which is then the call's end as before). An attempt that ended this way is tried again after the backoff while the deadline lasts, and the call ends with whatever the next attempt gives it.

A connection the peer accepted and never answers on is not covered by the connect timeout; the attempt bound covers it for those two paths.

## Consequences

A call whose only reachable node answers after more than 10 s is attached to on a later attempt. The first `Invoke`'s open and the streaming `Invoke`'s open still have no bound of their own against a node that accepts the connection and never answers (the call's deadline at the node and the keepalive silence after the stream opens are what end them): a row of `DEFERRED.md`. The specification gains an `[SD]` sentence in 17.4, indexed in 33.1.

## Alternatives considered

A setting on the client configuration for each bound: rejected for the reason above.
