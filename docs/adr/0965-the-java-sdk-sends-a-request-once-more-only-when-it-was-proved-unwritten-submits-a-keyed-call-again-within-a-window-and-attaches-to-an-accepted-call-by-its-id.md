# 0965. The Java SDK sends a request once more only when it was proved unwritten, submits a keyed call again within a window and attaches to an accepted call by its id

- Status: Accepted
- Date: 2026-12-19

## Context

The Rust SDK is the reference for what a caller may repeat. [0960](0960-the-java-sdk-speaks-grpc-through-grpc-java-and-proves-a-request-never-written-from-the-stream-tracer-erring-toward-written.md) fixes the proof of "never written"; this decision fixes what the Java SDK does with it, so that the three layers (the rpc, the submission, the accepted call) are reviewed against one text.

## Decision

**The rpc.** `invoke` is sent on the shared connection and, only when that sending is proved never written, once more on a connection of its own with the timeout that is left, counted on the monotonic clock; no second sending is made when no time is left. Any other status is sent once. A token is renewed once per submission across all its sendings. A sending is given up at the shorter of the call's timeout and the bound of an attempt, counted from the connection being made, and its connection is abandoned. `Cancel` and `GetCall` are asked at most three times, each on a new connection. A status the transport made up is `UNAVAILABLE`, whatever its code.

**The submission.** A call is submitted again only when the contract lets the node tell the second submission from a new call: an at-least-once op keyed by its request, or one whose key in the header is generated or named and not empty. At most four submissions are made, within the shorter of the call's timeout and sixty seconds, each with the call's key, header and client request id and what is left of its timeout, after a backoff that grows with each break (`sdk-resubmission-backoff`); the window and the deadline are the waits `sdk-resubmission-window` and `sdk-call-deadline`. The connection that broke is abandoned unless no node answered on it. Naming a key on any other op never makes the call submitted again. A stream that went silent before acceptance is not submitted again.

**The accepted call.** An accepted call is never submitted again: its stream is re-attached by id with full-jitter backoff from 100 ms to 10 s (`sdk-reattach-backoff`), each attempt bounded (`sdk-reattach-attempt`) and the whole re-attach by what is left of the call's deadline in whole microseconds (`sdk-reattach-deadline`). A status a later attempt may pass, and a node that answered nothing, are tried again; any other refusal ends the call `UNAVAILABLE`, executed `UNKNOWN`. A deadline that passed ends it `DEADLINE_EXCEEDED`, executed `UNKNOWN`. A progress report a new stream repeats is handed over once. The keepalive silence of three intervals (the interval clamped to one second to one hour, thirty seconds by default) and the five-second grace of a detach belong to the call's stream.

## Consequences

The sendings of one logical call are at most three per submission and twelve in all, as in Rust. The only place a call is repeated without the contract's say-so is the resend of a request that cannot have been written.

A call is submitted again by these rules and no other, which [0925](0925-a-call-is-submitted-again-only-when-the-contract-marks-it-and-a-key-is-sent-whoever-made-the-key.md) settled for every SDK: the op's contract marks it (`AT_LEAST_ONCE` with a key source: `keyedByRequest`, `generatingMissingKey`, or `keyedByHeader` on an at-least-once op) **and** a key is there to send, whoever made it. A key the caller names on a marked op is exactly as good as a generated one. A key on an op that is not at least once (`Op.keyedByHeader()` alone) never makes the call submittable again, because a break before acceptance of an at-most-once op deletes its dedup record and a second submission would run it twice. An op marked at least once with no key to send is not submitted again. The Java runtime already read it so; `CallRequestTest` and `OpTest` pin each side.
