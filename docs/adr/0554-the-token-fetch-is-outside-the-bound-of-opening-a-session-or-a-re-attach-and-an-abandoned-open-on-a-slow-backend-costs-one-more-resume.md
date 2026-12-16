# 0554. The token fetch is outside the bound of opening a session or a re-attach, and an abandoned open on a slow Backend costs one more resume

- Status: Accepted. Amends [0548](0548-a-responders-attempt-to-open-a-session-is-given-up-after-two-seconds-then-four-eight-and-ten-because-a-connection-nobody-answers-never-recovers-by-waiting.md)
- Date: 2026-12-16

## Context

[0548](0548-a-responders-attempt-to-open-a-session-is-given-up-after-two-seconds-then-four-eight-and-ten-because-a-connection-nobody-answers-never-recovers-by-waiting.md) bounds one attempt to open a Responder's `Session` or to re-attach a call, and abandons the shared connection
when the attempt is not answered. The review found that the bound also counted the fetch of the access token, which has its own
10 s bound. A token endpoint slower than the first 2 s bound made the first session attempt end as "no node answered the
session", which was false, and abandoned a gRPC connection that was never the problem.

## Decision

The token is fetched before the bounded part: `Gateway::hold_token` takes it (a held token that is current costs nothing), and the
bound then covers the connection, TLS and the node's answer to the rpc. A token that cannot be fetched is refused as before
(`RpcFailed::NoToken`) and abandons nothing. The log line "no node answered the session" now says what happened.

An open the SDK abandons is not undone on the node: a node that was resuming the Session had re-registered its registrations
and re-homed its attempts before the open ended, and the next open resumes again. On a Backend slow enough to hold an open for
the bound, each abandoned attempt costs one more resume; the node's resume is idempotent. The constants of 0539 and 0548
(attempt bounds of 2 s doubling to 10 s, the connect bound of 10 s) are new public behaviour of the SDK and are listed for the
maintainer.

## Consequences

A re-attach with a token fetch of its own is tested through the session path only; the re-attach takes its token by the same
`hold_token`.
