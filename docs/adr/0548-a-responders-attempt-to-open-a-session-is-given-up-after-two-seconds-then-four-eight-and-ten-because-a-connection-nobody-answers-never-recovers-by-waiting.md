# 0548. A Responder's attempt to open a session is given up after two seconds, then four, eight and ten, because a connection nobody answers never recovers by waiting

- Status: Accepted. Amends [0539](0539-every-channel-has-a-connect-timeout-and-one-attempt-to-re-attach-or-to-open-a-session-has-a-bound-of-its-own.md). Amended by [0554](0554-the-token-fetch-is-outside-the-bound-of-opening-a-session-or-a-re-attach-and-an-abandoned-open-on-a-slow-backend-costs-one-more-resume.md); [0627](0627-the-bounds-of-a-client-are-settings-and-a-first-rpc-a-node-does-not-answer-is-bounded.md)
- Date: 2026-12-16

## Context

The kind acceptance, run without the `preStop` wait and with the Responder's tracing on (13 runs, two of which lost an accepted call to `OVERLOADED`, executed `NO`), shows what keeps a Responder without a session for longer than `housekeeping.claim_grace`. In the run that kept its logs to the end, after its node sent `GoAway` the Responder opened its session again on the same channel: two attempts were refused at once (`tcp connect error` on both address families, 22 ms and 55 ms after the `GoAway`), and the third connected to `10.178.5.2:30700` (the NodePort) and was neither answered nor refused. It stayed so until the 10 s bound of one attempt ([ADR 0539](0539-every-channel-has-a-connect-timeout-and-one-attempt-to-re-attach-or-to-open-a-session-has-a-bound-of-its-own.md)) ended it: "no node answered the session; the responder opens it again on a new connection" came 10.0004 s after the attempt began, and the reopened session was registered 60 ms later. The Responder had no session for 10.18 s. A call admitted in that gap to an op that declares no `wait_for_responder` waits `claim_grace` (5 s by default) and ends `OVERLOADED`, executed `NO`, exactly as the specification says and as a test now pins; the other failed run shows the same three steps.

What was seen: the three attempts and their ends in the Responder's log; the 10 s bound ending the third. What is inferred, not seen: why the third connect was not answered. The probable cause is a NodePort whose rule still sent the connection to an endpoint that had gone; the kind node offers no `nf_conntrack` file and no packet capture was taken, so it was not proven. What the fix needs is only what was seen: an attempt nobody answers is not recovered by waiting longer for it.

## Decision

The bound of one attempt to open a Responder's `Session` is no longer the constant 10 s of an attempt on a call. The first attempt, and the first after an attempt a node answered (opened or refused), is given up after 2 s; each attempt after one that no node answered is given up after twice the bound of the one before it, up to the 10 s of [0539](0539-every-channel-has-a-connect-timeout-and-one-attempt-to-re-attach-or-to-open-a-session-has-a-bound-of-its-own.md). The connection is given up and the backoff of consecutive failures applies as before. The bound of an attempt to attach is unchanged. The constants are not settings, for the reason 0539 gave.

## Consequences

In the run above the Responder would have reopened after about 2.1 s, inside the 5 s of `claim_grace`, so the call would have been claimed. A link on which opening a session (connection, TLS, token and `Welcome`) takes more than 2 s loses up to 2 s, then 4 s and 8 s, to attempts it abandons, and succeeds once the bound has grown past what the link needs; a link slower than 10 s fails as before. Each abandoned attempt costs one connection. A node that answers within 2 s is unaffected.

The window is narrowed, not closed: a call to an op without a declared wait, admitted while a Responder reconnects, still ends `OVERLOADED` if the Responder is away longer than `claim_grace`, which the guide now says.
