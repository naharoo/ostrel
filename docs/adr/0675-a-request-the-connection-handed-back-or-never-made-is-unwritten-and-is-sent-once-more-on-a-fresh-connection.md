# 0675. A request the connection handed back or never made is unwritten, and is sent once more on a fresh connection

- Status: Accepted. Amends [0229](0229-the-session-reads-its-status-without-waiting-and-a-canceled-request-is-not-trusted-as-unwritten.md)
- Date: 2026-12-17

## Context

`proves_never_written` read two things from an rpc's failure: a `ConnectError` and a remote `REFUSED_STREAM` reset. A call started in the instant after its connection broke was handed to a connection that was closing, and `hyper` reported it as canceled: the sdk could not tell a request it never wrote from one the node may have run, so an unkeyed call ended `UNAVAILABLE` with `executed: UNKNOWN` where a second sending would have been safe.

## Decision

A failure of the channel is an `Unwritten` error, under an `UNAVAILABLE` status that keeps it as its source, in three cases: the connection could not be made (the connect, the TLS or the HTTP/2 handshake failed or passed its bound); the connection was closed when the request was to be sent; and `hyper` handed the request back (`TrySendError::message`), which it does only for a request it never gave to the HTTP/2 connection (a request queued on a connection whose task ended drops with the queue). A request that `hyper` took and the connection then broke under is not handed back, so it proves nothing, as before. `proves_never_written` reads `Unwritten` in place of `tonic`'s `ConnectError`, and a remote `REFUSED_STREAM` reset as before.

What the sdk does with the proof is unchanged: the `Invoke` is sent once more on a connection of its own whatever the call is, keyed or not, and that sending is not a submission. The test that pins it holds the connection's two tasks, cuts the node's side, and lets the tasks learn of it only after a request is queued: the call is submitted again and the node runs it once, for a keyed and an unkeyed call alike. A handshake that fails is unwritten too, so a peer that resets every connection is asked twice per submission, once on each link; the number of submissions a keyed call makes is the same.

## Consequences

A call started as its connection closes no longer ends `UNAVAILABLE` for the caller to decide: it is served. A connection that breaks after `hyper` took the request is still ambiguous and still ends as before.

## Amendment (2026-12-17)

"Passed its bound" means the bound of the connection attempt. The bound of an attempt counts from the moment the request has a connection (see [ADR 0627](0627-the-bounds-of-a-client-are-settings-and-a-first-rpc-a-node-does-not-answer-is-bounded.md)), so a dial never ends a request as silence: it ends it as unwritten, whichever of the two bounds is the shorter.
