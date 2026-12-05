# 0093. The responder runtime: a token fetch that never answers, and an `UNAUTHENTICATED` that repeats

- Status: Accepted. Amends [0084](0084-rust-sdk-responder-runtime-and-handler-trait.md)
- Date: 2026-12-05

## Context

[ADR 0084](0084-rust-sdk-responder-runtime-and-handler-trait.md) says that a token that cannot be fetched at a heartbeat
is logged and the Session goes on, and that a second `UNAUTHENTICATED` after the renewal ends the responder. A review
of the implementation found both claims untrue in a case the ADR did not think of:

- The Session loop awaited the token fetch inside the arm that sends the heartbeat, and the HTTP client of the token
  request had no timeout. A token endpoint that accepted the request and never answered parked the whole loop: no frame
  was read, no heartbeat or result written, and silence was never detected, until the node let every lease lapse and
  failed every in-flight attempt `RESPONDER_LOST`.
- A Session that was registered and then ended `UNAUTHENTICATED` renewed the token and reconnected whatever came before,
  and a Session that got as far as being registered starts the backoff over, so a node that ends every renewed Session
  the same way made the responder reconnect for ever at the first backoff window.

## Decision

**A request to the token endpoint gives up after ten seconds, and a request that gave up is the endpoint being
unreachable.** It is the same `TokenError::EndpointUnreachable` the connection failing is, so it is transient: a
responder opening a Session retries after its backoff, and a caller's rpc reports it as an `UNAUTHENTICATED`
interruption as before. Ten seconds is long for a token endpoint that works and short against the lease a
silent Session has to keep.

**A Session never waits for a token fetch.** The Session starts the fetch at a heartbeat if none is outstanding and goes
on serving; the answer is handled when it arrives: a new token is sent as `ReAuth`, a failure is logged as before. At
most one fetch is outstanding per Session. The heartbeat is written first, so a Session whose endpoint is down still
heartbeats on time.

**A Session ended `UNAUTHENTICATED` renews the token once; ended `UNAUTHENTICATED` again, it ends the responder** with
`ServeError::Refused` carrying the code and the node's message, as the open path does. The renewal is forgotten, so that
a later `UNAUTHENTICATED` is the first of a new one, once a Session has stayed open for a minute. A renewed token the node
kept serving for that long was accepted; the node ending it afterwards is an expiry, not a refusal of the credentials.

**Progress is not scheduled while the node has not confirmed every registration.** Nothing is written until it has, so
a report that waits for that must not wake the Session loop either.

**The ops of one registration belong to one contract, and the check is made at `run()`.**
[ADR 0087](0087-one-session-for-every-contract-a-responder-serves.md) keeps a contract as the unit of registration; a
`Handlers` value built from ops of two packages is `RegistrationError::OpsOfTwoContracts`, before a frame is sent, like
every other mistake of the builder. `only` may narrow such handlers to the ops of one package.

**An invocation without a client identity is unreadable.** The node writes the client of every call; its absence is a
malformed invocation like a missing deadline, reported as `InvocationFault::NoClient`, and no handler runs on an
identity-less call.

## Consequences

- A token request to a slow but working endpoint fails after ten seconds. The timeout is a constant of the SDK, not a
  setting; a deployment whose endpoint legitimately takes longer is the case that would make it one.
- A node that ends a freshly renewed Session `UNAUTHENTICATED` within a minute ends the responder, which then needs its
  credentials looked at; a supervisor restarts it, and nothing in flight is lost that the node's leases do not already
  fail.
- The first fetch of a Session, made right after the Welcome, still waits for the token; it is held, so it does not
  reach the endpoint unless the token passed its renewal point since the Session opened, and the request timeout bounds it.

## Alternatives considered

**Timing out the fetch inside the Session loop only.** Rejected: a caller's rpc waits on the same fetch, and the HTTP
request is the one place every caller of the token endpoint passes.

**Counting `UNAUTHENTICATED` Sessions without a time.** Rejected: a responder that lives for days sees its token expire
more than once, and ending it on the second expiry would be an outage the node never asked for.
