# 0214. A request proved never written is submitted once more on a fresh connection

- Status: Accepted
- Date: 2026-12-09

## Context

A call an SDK `Client` starts as its connection breaks can fail `UNAVAILABLE` with `executed: UNKNOWN`
although no byte of it was written, and the node refuses a stream past `max_concurrent_streams_per_connection`
with `REFUSED_STREAM`. The maintainer decided that a request never written may be submitted once more in any
delivery mode, keyed or not, because a request never written cannot have executed. What the transport lets
the SDK prove was read from the locked `h2` 0.4.21, `hyper` 1.13.0 and `tonic` 0.14.9: a `Status` returned
by the channel keeps the original error as its `source()`, and the chain is walked with `downcast_ref`; no
message text is read.

## Decision

A failure of the `Invoke` rpc qualifies when its chain holds:

- a `tonic::ConnectError`, which wraps every error of the connector (TCP connect and TLS handshake): no
  request existed on that connection yet;
- an `h2::Error` that is a reset (`is_reset`), received from the peer (`is_remote`, so never one the library
  detected), with reason `REFUSED_STREAM`, which HTTP/2 defines as a stream the peer did not process.

`Gateway::invoke` is the one place of the rule. A qualifying failure is followed by one more submission, on a
connection made for it alone (`Link::Fresh`, so never the connection that refused), with the same header
except that its timeout is cut to what the call's own timeout has left. No submission is made when none is
left: the call ends with the first failure. A second failure, qualifying or not, ends the submission as it is
(`UNAVAILABLE`, `executed: UNKNOWN` for a transport failure): a submission is sent on a fresh connection at most once.
Every other failure ends as before.

A request proved never written is not a submission a node could have read, so its second sending does not
count toward the four submissions of a keyed call, and it is allowed in every delivery mode, `AT_MOST_ONCE`
included, which the rule that an `AT_MOST_ONCE` call is never submitted again does not touch. Each submission
of a keyed call may be sent once more on a fresh connection and once more with a renewed token, and the token
is renewed at most once in a submission, so a submission is sent at most three times and the call reaches the
network at most twelve times, of which at most four could have been read; the outcome of a submission is the outcome of its last sending, and the 60 s window
of resubmission bounds every sending of a resubmission.

## Consequences

A caller of an unkeyed call no longer sees an error where a second attempt would have succeeded when the
connection could not be made or the node refused the stream.

Not qualifying, and why: a `GOAWAY` (an `h2::Error` carries no last stream id, and the same error kind reaches
a stream the peer did process when it ends the connection); hyper's `Canceled` (it is produced only before a
request is handed to the connection, but no test of this crate can produce a real one deterministically, so
it is not trusted); a reset with any other reason, a cut connection, an `io` error, a handshake error (a
`hyper::Error` indistinguishable from one of a call), a timeout, a status a node wrote.

An h2 client honours the `SETTINGS_MAX_CONCURRENT_STREAMS` of its peer and queues a stream past it, so a node
refuses a stream for that limit only when the client opened it before the peer's settings arrived.
