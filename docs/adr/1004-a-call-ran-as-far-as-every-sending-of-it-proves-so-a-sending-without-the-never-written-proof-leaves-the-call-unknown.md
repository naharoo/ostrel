# 1004. A call ran as far as every sending of it proves, so one sending without the never-written proof leaves the call unknown

- Status: Accepted
- Date: 2026-12-19

## Context

ADR 0924 ends a call no sending of which reached a node `UNAVAILABLE` and not executed, and ADR 0925 says when a call is submitted again. The first TypeScript tally read the proof from the last failure only, which was wrong in two places: a sending the gateway answered `UNAUTHENTICATED` was followed by sendings never written and the call ended `executed: no`, and a submission cut by the resubmission window after its header was written was not counted at all.

## Decision

`executed: no` needs the never-written proof for every sending of the call. A `Sendings` tally lives for one call and is given to the gateway for every sending of it. A sending is marked unproven unless it ended with a failure proven never written, and a sending still in flight when the call ends (the cut of the resubmission window) counts as unproven. `invoke` converts a never-written refusal to `UNAVAILABLE` and not executed only while the tally has no unproven sending, and the keyed loop reads the same tally to end `UNKNOWN`. Only the unary `Invoke` ever reports `no`; a stream, an attach, a cancel and a status read end `unknown` at best.

The tests: the window cut after the header, `UNAUTHENTICATED` followed by never-written sendings for a keyed and an unkeyed call, and the keyed degradation (the last sending never written after an earlier submission that may have been). Each is mutation-checked: never recording an unproven sending fails five tests, ignoring a sending in flight fails the window-cut test.

## Consequences

The tally is the single place the property lives. A future sending path must begin and end its sending on the tally, or the call it belongs to cannot claim `no`.
