# 0521. The feeders of the completeness scenario follow the manual clock, so the second stream is queued and not ended OVERLOADED by a heartbeat that lands between the claim and the dispatch

- Status: Accepted
- Date: 2026-12-15

## Context

With the Broadcast made before the two held streams, the completeness scenario sampled no queue depth, three runs in three. The second stream is dispatched while the Backend still holds the credit the feeders advertised before the first claim. A real-time heartbeat of the feeders that lands between the claim and the dispatch advertises the credit the node holds, zero, and a stream that asks for no wait then ends `OVERLOADED` at dispatch: it is never in flight, never queued. That is the behaviour the spec gives a no-wait call against an advertised zero, and the node is right. The scenario depended on no real-time heartbeat landing in that window, which is the window the retry scenarios documented before.

## Decision

The scenario's feeders follow the cluster's manual clock (`feed_responder_on_the_manual_clock`), so their heartbeat renews only when the scenario moves the clock, and the Broadcast goes back before the held streams. Two scenarios hold both orders open: the second stream waits in the queue and its depth is sampled while no heartbeat has landed, and a stream dispatched after a heartbeat advertised zero ends `OVERLOADED` and is never queued; the second was seen to fail once the clock move that brings the heartbeat was removed, the first once a move was made before the dispatch. The Responder that answered the Broadcast is kept by the scenario: it was killed when its handle was dropped.

## Consequences

The scenario no longer depends on how long a claim takes to be followed by a dispatch. The other scenarios of the suite whose assertions depend on the credits of a real-time Responder are not searched yet; the row of `DEFERRED.md` that described the Broadcast order as an open defect is deleted, and the search is left to the maintainer.
