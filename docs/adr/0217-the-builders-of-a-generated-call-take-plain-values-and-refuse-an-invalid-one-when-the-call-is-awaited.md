# 0217. The builders of a generated call take plain values and refuse an invalid one when the call is awaited

- Status: Accepted
- Date: 2026-12-09

## Context

The spec's caller example shows `.on_behalf_of(user_jwt)`, `.timeout(Duration::from_secs(10))` and
`.metadata("x-ostrel-meta-region", "eu")`. The SDK had typed values (`UserToken`, `CallTimeout`,
`MetadataName`) that the caller parses first, with a `?` at the call site, and the compiled example
and the spec were bent to that shape. Ostrel has no users, so the better API wins over the current one.

## Decision

The generated builders `on_behalf_of(&str)`, `timeout(Duration)` and `metadata(&str, &str)` keep the
values as given. Awaiting the call (and starting a Broadcast) reads them in the order key, user token,
timeout, group, metadata; the first invalid one ends the call with the SDK's
`Interruption::InvalidRequest`, executed `NO`, naming the value (`the user token of the call is not
valid: …`, `the timeout of the call is not valid: …`, `the metadata name of the call is not valid: …`),
and nothing is sent. The typed values stay the vocabulary of the untyped `Call`, the lower level.

## Consequences

A caller writes no `?` for a builder. A refusal is one more way a call ends, and it is the same one an
empty idempotency key already ends with. The builders of the untyped `Call` still return typed errors
at the call site.

## Alternatives considered

Typed builders with a fallible `?` at the call site (the part 5 shape): rejected, the spec's shape is
the simpler API and the refusal is the same error either way.
