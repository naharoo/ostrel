# 0142. A cancel by key is served to a caller that lists cancel_by_key, and its refusals are the statuses of a cancel by call id

- Status: Accepted. Amended by [0171](0171-the-answer-to-a-cancel-carries-the-calls-status-only-for-a-party-the-attach-rule-admits-and-its-state-alone-for-any-other.md)
- Date: 2026-12-07

## Context

The core cancels by key ([ADR 0112](0112-the-core-reads-writes-and-scopes-an-idempotency-key-and-answers-a-duplicate-from-what-admit-says.md)) and the wire declares the `KeySelector` ([ADR 0134](0134-the-wire-changes-of-the-reliability-milestone-are-made-once.md), [ADR 0136](0136-a-not_found-of-a-cancel-by-key-does-not-say-that-the-call-has-ended.md)); the node answered every key selector `UNIMPLEMENTED`. [§30.9](../spec/30-sdks-codegen.md) says a feature is used only if both sides list it, and names `cancel_by_key`. The spec does not say what a caller that does not list it gets, nor the status of each refusal of the core.

## Decision

- A caller lists its capabilities in the `ostrel-capabilities` metadata of the RPC. A cancel with a key selector from a caller that does not list `cancel_by_key` is answered `UNIMPLEMENTED`, as it was before the node served it, and the core is not asked. A call-id selector needs no capability.
- The `ostrel-capabilities` metadata is read as one comma-separated list of exact, case-sensitive names: the elements are trimmed of surrounding whitespace, an empty element names nothing, a name that only contains or extends another is another name, several header values are read as one list, and a value that is not text lists nothing while the other values are still read. The spec gives the header's form only as a comma-separated list; the `Hello` of a Session carries its capabilities as a repeated field, so no second parser of the header exists.
- A key selector whose `op` is not an op id (an empty one included) is `INVALID_ARGUMENT` naming why, before the core is asked. An empty or illegal key is the core's to refuse (`INVALID_ARGUMENT`).
- The answer of the core maps as a cancel by call id does: a call cancelled or finished answers the `CallStatus` of that call read by its call id for the party that asked; no call holding the key, or one the cancel rule does not let the party cancel, is `NOT_FOUND` with the detail `unknown call`, so a key of another scope reveals nothing; a party with no dedup scope is `PERMISSION_DENIED`, an unknown op `NOT_FOUND` (`unknown op`), an unresolved scope `INVALID_ARGUMENT`, and a Backend failure `INTERNAL` without its cause.
- A cancel by key applies of an `Invoke`'s resolution only the part that hides an op, before any Backend read: an op the listener the cancel arrived on does not show (an unknown op, an op none of whose served labels it exposes, an op exposed only through a label no listener can serve) is refused with the rejection an `Invoke` of it gets, `NOT_FOUND` with the detail `unknown op`, byte for byte the answer of an op that does not exist, so a cancel by key cannot enumerate the ops a listener hides nor cancel their calls. The rule is one function (`ensure_visible_on`), which `resolve_op` and every path that names a call by its id apply as well ([ADR 0165](0165-every-path-that-names-a-call-by-its-id-applies-the-listeners-expose-to-the-calls-op.md)). A cancel is never refused because the op can no longer be called: an exposed op whose contract became INVALID keeps its calls cancellable by key as by call id, reading the policy as a cancel by call id does; only an op whose options do not read, and so has no scope to compute, is refused `POLICY_INVALID`.
- The key is checked before the op, so a malformed key is `INVALID_ARGUMENT` for a hidden op and a missing one alike.
- `Accepted` of an `Attach` carries `attached: true` (the attachment joins a call by its id) and, like every `Accepted`, the node's `invoke_keepalive_interval` in `keepalive_interval`, the value its own keepalive uses.

## Consequences

An SDK that implements a cancel by key lists `cancel_by_key`; one that does not is told it is not served, never `NOT_FOUND`. A caller cannot tell a key of another scope from a key no call holds.
