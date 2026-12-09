# 0112. The core reads, writes and scopes an idempotency key, and answers a duplicate from what `admit` says

- Status: Accepted. Amends [0038](0038-attach-and-cancel-by-creating-client.md). Amended by [0136](0136-a-not_found-of-a-cancel-by-key-does-not-say-that-the-call-has-ended.md), [0212](0212-a-caller-that-joins-a-call-is-told-the-values-of-that-call.md)
- Date: 2026-12-05

## Context

[§14](../spec/14-idempotency-dedup.md) says where a key comes from, what it may be, which scope it lives in and what each admission and each final outcome does to its Dedup Record. [ADR 0098](0098-dedup-records-are-claimed-by-admit-and-settled-by-the-call-that-owns-them.md) put the record, the claim and the rule from a final outcome to the record in the Backend, and [ADR 0109](0109-a-cancel-by-key-is-the-cancel-of-the-call-a-record-names-and-the-event-stream-of-a-node-is-the-one-the-port-has.md) put cancel by key there too. The core refused every op that sets a key and built no claim. The spec leaves several things to the implementation: what "printable" is, what a key field of an absent message is, whether an op that reads a field keeps a key the caller also sent, when an anonymous scope is refused, how the hash of a request is deterministic, what the core answers a duplicate of each kind, and how a by-key cancel is authorised and what it tells a caller whose first answer was lost.

## Decision

**A key is one to 256 bytes of text that prints.** `IdempotencyKey::parse` is the one place that checks a key, after it is written: empty is `Empty`, over 256 bytes is `TooLong` with its length, and a Unicode control character (category `Cc`, so also the C1 range and `DEL`), a line or paragraph separator (U+2028, U+2029) and a bidirectional control (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069) are `NotPrintable`, so no key reorders or splits the text of a log line or a screen that shows it. A space and a letter of any script print. The same function checks the key of a header, the canonical text of a field and the key of a cancel by key, so no rule is written twice.

**A key field is read from the decoded request.** A string is the key as it is, bytes are base64url without padding, an integer is its decimal text. An empty string or empty bytes is missing. An integer field with explicit presence (`optional`) must be set, and zero is a key when it is; an integer field without presence is any value, zero included. A field behind a message that is absent is missing, whatever its type, so an integer under an absent message is never the key `0`. Every missing key is `REJECTED/INVALID_ARGUMENT` naming the field's path.

**An empty key in the header is an empty key, not no key.** A caller that sends the key header with no text is refused as `Empty` like any other empty key; only a caller that sends no key header claims none.

**An op that reads a field ignores the key the caller sends beside it**, as the spec says, with a debug log. An op that reads the header takes the key the caller sent and claims none when the caller sent none. A key sent to an op that sets none is still rejected `INVALID_ARGUMENT` ([ADR 0099](0099-what-the-first-milestones-calls-scenarios-pin-where-the-spec-says-two-things.md)). The header key an `AT_LEAST_ONCE` op requires belongs to the stage that serves `AT_LEAST_ONCE` and is a row of the milestone plan.

**An anonymous scope is refused only when a call claims a key.** The spec says an empty scope is refused "for idempotent ops"; read literally that refuses every call to a header op that sent no key, which the same section says claims no dedup. A call that claims a key and has no scope is `REJECTED/INVALID_ARGUMENT`; a call that claims none is admitted, with its empty scope stored as before.

**The hash of a request is its canonical encoding.** `canonical_encoding` writes the fields of the decoded request in the order of their numbers, the entries of a map in the order of their keys, a repeated scalar field packed, a field that holds its default unwritten unless it has explicit presence, and the fields the message does not know after the known ones in the order they were received; `request_hash` is its SHA-256. Both Backends compare the 32 bytes and nothing else. A group is written as a length-delimited message, which no `proto3` contract declares.

**What the core answers `admit`.** The Backend's answer decides, and the core dispatches only a call the Backend newly admitted.

| `admit` answers | The caller gets |
|---|---|
| `Admitted` | a call of its own, dispatched at once |
| `Attached` of an `IN_FLIGHT` record, or of a `COMPLETED` record with `cached` true, new or replayed | `Accepted` with `attached` true and the first call's id, a deadline of its own, and nothing dispatched; the stream then waits on the first call, which is immediate when it finished |
| `Attached` of a `COMPLETED` record with `cached` false | `RESULT_EXPIRED` with the code, `executed` and attempts the first call ended with, read from its record; no `Accepted` |
| `Conflict` | `IDEMPOTENCY_CONFLICT`, `executed` `NO`, `call_id` of the first call; no `Accepted` |

A first call whose record cannot be read for `RESULT_EXPIRED` is `INTERNAL/BACKEND_AMBIGUOUS` naming it when the Backend failed, and `INTERNAL` when the Backend says the record kept no result of a call it no longer holds, which contradicts it. An `Attached` or `Conflict` of a call that claimed no key, and any `Throttled` while the core builds no quota, is a contradiction of the Backend as before. The deadline of an attachment is the one a call of the op would get, so a duplicate never waits longer than the op allows.

**The record lifecycle is the Backend's.** The core passes what it needs: the window, the scope expression and `max_cached_result_bytes` of the op's effective policy reach the snapshot of every keyed call, so the Backend settles the record at the call's end. The table says which test pins each row of the lifecycle.

| Final outcome | Record | Pinned by |
|---|---|---|
| `OK`, non-retryable declared error | `COMPLETED`, cached within the limit | F138, F145; `a_duplicate_after_completion_gets_the_cached_result_and_runs_nothing` |
| over the limit | `COMPLETED`, not cached; the duplicate is `RESULT_EXPIRED` | F145, F139; `a_duplicate_of_a_result_over_the_cache_limit_ends_result_expired_with_the_code_the_call_ended_with` |
| Broadcast `INCOMPLETE` | `COMPLETED` | F181 (Broadcast stage) |
| `RESPONDER_FAILED`, `NO_RESPONDERS`, and every code that proves nothing ran or may be repeated | released | F138; `a_call_that_failed_releases_its_key_so_the_same_key_runs_again`, `a_call_nothing_executed_releases_its_key_so_the_same_key_runs_once_a_responder_serves` |
| `DEADLINE_EXCEEDED`, `CANCELLED` with a running attempt | `IN_FLIGHT` until the attempt stops | F49, F79, F160; `a_duplicate_of_a_call_that_is_stopping_attaches_and_starts_no_second_execution` |
| `REJECTED`, `THROTTLED` | none was created | `every_illegal_shape_of_a_key_is_rejected_and_writes_nothing`, `a_call_whose_required_idempotency_key_field_is_empty_is_rejected_invalid_argument_and_nothing_is_written` |
| `IDEMPOTENCY_CONFLICT`, `RESULT_EXPIRED` | unchanged | F22, F140; `another_request_under_the_same_key_ends_idempotency_conflict_naming_the_original_call` |
| the window passes | absent | F24; `a_duplicate_after_the_dedup_window_runs_anew` |

**A cancel by key is authorised on the call the record names.** `Cancellations::cancel_by_key` writes the key as an admission does, computes the party's scope from its own identity and the op's scope expression (an op the node holds no policy for is `NOT_FOUND`, an anonymous party `PERMISSION_DENIED`, a key that is no key `INVALID_ARGUMENT`, none of them reaching the Backend), reads the live record of `(op, scope, key)` and the call it names, applies the op's `authz.cancel` to the party and that call as a cancel by call id does, and only then asks the Backend to cancel that call by its call id, which is the one atomic step. [ADR 0038](0038-attach-and-cancel-by-creating-client.md) says a cancel by key is scope-only; the default rule already lets every party of the call's scope cancel it, so by default nothing changes, and an op whose `authz.cancel` forbids a party now forbids it by key as well, which the scope alone would not have. A rule that refuses the party, a record that is absent and a call that is gone are one answer, `NotFound`, so no key is confirmed to a party that may not cancel it.

**What `NotFound` tells a caller.** `Cancellations::cancel_by_key` answers `CancelResult::NotFound` for a key that no live call of the party's scope holds. That includes the call this same party cancelled before, when its call was not yet claimed: a cancel of such a call completes it `CANCELLED`, executed `NO`, and releases its record, so the cancel sent again finds none ([ADR 0109](0109-a-cancel-by-key-is-the-cancel-of-the-call-a-record-names-and-the-event-stream-of-a-node-is-the-one-the-port-has.md)). The answer the wire gives is `NOT_FOUND`, and it must say that no call holds the key now and that a call this caller already cancelled by it ended `CANCELLED` and is read by the id its first answer carried; the first answer of a cancel names that id. The frame is M2-3's, with the key selector of `CancelRequest`.

**The sweepers sweep the Dedup Records.** `SWEPT` gains `Dedup`, after the families the calls leave, so a node that serves keyed ops deletes the expired records and the answers to attaches and conflicts that nothing reads.

## Consequences

An op with an idempotency key is served: duplicates run once, a duplicate after completion reads its cached result or `RESULT_EXPIRED`, and the key is free again exactly when [§14.6](../spec/14-idempotency-dedup.md) says. `Accepted.attached` is the value the core computes, through the frame field the edge already had, so the scenario of M2-3 for it is already written. The core gains `sha2` and `base64`.

A cancel by key costs two reads before the cancel. A caller cannot tell a key that is held by another scope from one nobody holds, and cannot tell either from a call it may not cancel.

The wire still has no key selector, so no end-to-end scenario cancels by key; the core tests pin that a party reaches no key outside its scope.

A cancel by key reads the record and the call, applies `authz.cancel`, and cancels the call it read by its call id, never by the key. If that call ended and its key went to another call of the scope in between, the Backend answers for the finished call, which is the truth, and the other call, whose rule was never applied, is untouched. The Backend's key selector ([ADR 0109](0109-a-cancel-by-key-is-the-cancel-of-the-call-a-record-names-and-the-event-stream-of-a-node-is-the-one-the-port-has.md)) stays in the port for a caller that has no record to read; the core's use case does not use it.

## Alternatives considered

- **Cancel by key authorised by scope alone**, as [ADR 0038](0038-attach-and-cancel-by-creating-client.md) reads. Rejected: it would let an op's `authz.cancel` be bypassed by naming a key, for no gain, since the default rule already includes the scope.
- **Refusing an anonymous scope for every call of an idempotent op.** Rejected: it would refuse calls that claim no key and ask nothing of dedup.
- **Hashing the bytes the caller sent.** Rejected: two encodings of one request would then conflict, and a JSON request transcoded in a later milestone would never equal its protobuf twin.
