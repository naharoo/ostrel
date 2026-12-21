# 0967. A call every sending of which the Java SDK proved never written ends executed NO

- Status: Accepted
- Date: 2026-12-19

## Context

The Rust SDK ended such a call `UNAVAILABLE` with executed `UNKNOWN`, which understated what it knew: nothing can have run a call whose every sending was proved never written. The conformance harness settled it as `NO` and pins two scenarios to it.

## Decision

When the only sending of a request, or both of its two, were proved never written ([0960](0960-the-java-sdk-speaks-grpc-through-grpc-java-and-proves-a-request-never-written-from-the-stream-tracer-erring-toward-written.md)), or the first was and no time was left for a second, the rpc fails as unwritten and the call ends `UNAVAILABLE`, executed `NO`, whether or not it is keyed. Only the proof licenses `NO`:

- A second sending that may have been written is `UNKNOWN`.
- A keyed call that an earlier submission of may have been written is told the break of that submission, `UNKNOWN`, whatever the later submissions were.
- A sending that the gateway answered `UNAUTHENTICATED` may have been read, so it poisons every sending after it, the renewals included: the call is `UNKNOWN` even when each later sending was proved unwritten.
- A cancel, a status read or an attach that never reached a node says nothing of the call it names and stays `UNKNOWN`.
- A token that could not be fetched is `REJECTED/UNAUTHENTICATED`, executed `NO`, as before.

Only an `Invoke` of a request-response call reports `NO` this way.

## Consequences

The conformance scenarios pinned to `NO` pass only by using the proof, not by a failure of the transport. A caller may repeat such a call without a key.
