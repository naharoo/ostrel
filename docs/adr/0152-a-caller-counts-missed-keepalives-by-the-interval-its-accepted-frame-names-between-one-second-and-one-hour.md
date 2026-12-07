# 0152. A caller counts missed keepalives by the interval its `Accepted` frame names, between one second and one hour

- Status: Accepted
- Date: 2026-12-07

## Context

The spec says a node tells the caller its keepalive interval in `Accepted.keepalive_interval` and that an SDK
which misses three keepalives in a row treats the stream as broken. It says nothing of an interval that is
zero, negative or absurd, and an older node names none. The caller runtime used one constant for every node.

## Decision

- The silence after which a caller calls a call stream broken is three times the interval the last `Accepted`
  of that stream named.
- A node that names none, or names zero or less, is read as naming the default of an older node, 30 seconds.
- An interval below one second is read as one second, so no caller spins on a silence of no time, and one
  above one hour is read as one hour, so no caller waits days on a node that is gone.
- Before the `Accepted` frame of a stream, the default applies; every `Accepted` of a stream (an `Attach`
  stream carries its own) sets the interval for the frames after it.
- The caller sends no keepalive of its own on a call stream: the interval only measures the node's.

## Consequences

A node configured with a short interval is believed down sooner, which is what the interval is for. The
floor and the ceiling are the caller's, and a node that needs another interval changes its own configuration.
