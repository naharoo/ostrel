# 0215. A resumed Session heartbeats as it opens

- Status: Accepted
- Date: 2026-12-09

## Context

A stop notice (a cancel, an attempt timeout, a call deadline) is published to the Sessions a node has open at
that moment. A responder with no Session then (its token expired, its link broke) learns of the stop from the
`HeartbeatAck` of the Session that resumes. The SDK sent its first heartbeat one `heartbeat_interval` after the
`Welcome`, so a handler whose call had ended while the responder had no Session ran on for that interval.
Nothing is deployed, so the cadence the spec describes may change.

## Decision

A responder that opened a Session with a `Resume` in its `Hello` writes a `Heartbeat` as soon as the node has
confirmed every registration it holds and the credits of each have been granted, and keeps its cadence from
that instant: the next heartbeat is one `heartbeat_interval` later. A heartbeat advertises the credits the
responder holds, so one written before the confirmations and the grants leaves the responder advertising no
credit, and a call that waits for none ends `OVERLOADED`, until the next heartbeat. The heartbeat lists the attempts in flight as every heartbeat
does. A first Session, which carries no `Resume`, is unchanged: its first heartbeat comes one interval after
the `Welcome`. The condition is that the `Hello` asked to resume, not that the node listed `resume`: a node
that does not list it registers the responder afresh, and the handlers of its earlier Session still run.

## Consequences

A handler whose call ended while the responder had no Session is told at the resume. A resume costs one frame
more than before. The sentence of the responder protocol that names the heartbeat cadence says so.
