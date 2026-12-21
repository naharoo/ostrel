# SDK protocol conformance

One set of scenarios proves that every SDK speaks the gateway protocol the same way. A scripted HTTP/2 node
plays the gateway and the token endpoint; a driver (a small program written with an SDK) is told what to do on its
standard input; the runner checks, step by step, that what the SDK put on the wire is what the scenario says and
that it did nothing else.

```
just sdk-conformance rust        # the Rust SDK, through crates/ostrel-sdk-conformance/src/bin/rust_driver.rs
ostrel-sdk-conformance run --driver "<command>" [--scenarios <dir>] [--scenario <name-with-stars>] [--junit <file>]
```

The runner exits 0 when every scenario passed, 1 when one failed, 2 when nothing could be played. It prints `PASS` or
`FAIL <name>: <why>` per scenario and, with `--junit`, writes a JUnit report.

| Path | What |
|---|---|
| `scenarios/caller/`, `scenarios/responder/` | The scenarios every port must pass. |
| `selftest/` | Scenarios that prove the runner against a driver with no SDK; not for ports. |
| `PROTOCOL.md` | The driver line protocol, its commands and the time seam. |
| `vocabulary.md` | The commands of a driver and the shapes of what they answer. |

### What the reference does not show

- The Rust responder never writes a `SessionHalfClose` (the protocol allows it and nothing needs it). Every
  scenario reads each frame the responder writes, so one written would fail them: a port must write none either.
- That a call whose connection could not be made is sent again on a new connection cannot be proven from the node's side: a closed listener shows nothing, and a node that accepts and drops a connection cannot make a client's classification of it deterministic (a correct Rust SDK failed such a scenario 3 runs in 20). Each port proves it with its own unit tests, as the Rust SDK does in `transport_test`; the REFUSED_STREAM resend is proven here, where the node sees each stream.
- The Rust driver builds calls with the SDK's raw `Call` and says what generated stubs would mark with `dedup`
  (`vocabulary.md`). What code generation puts on a call, the resubmittable marking, the descriptor hash and the
  request type name, is therefore not proven here, and each port's own generated-stub tests have to.

## A scenario

```yaml
name: reattach_after_loss          # unique, [a-z0-9_]; the file is named after it
summary: one line a person reads in a failure
covers: [reattach, timeout]        # free tags a person reads; nothing checks them
driver_env: {SOME_SETTING: x}      # optional, added to the driver's environment
steps:
  - command: {cmd: invoke, as: c1, wait: false, with: {op: acme.orders.v1.Orders/Create}}
  - accept: {rpc: Invoke, as: s1, headers: {ostrel-sdk: $driver_sdk_header}}
  - expect: {from: s1, frame: {header: {op: acme.orders.v1.Orders/Create, timeout: {$le: 60s}}}}
  - send: {to: s1, frame: {accepted: {call_id: c-1, keepalive_interval: 5s}}}
```

A scenario is loaded and checked as a whole before anything runs: an unknown field, a name used before it is
introduced, a pattern that does not compile or a step in the wrong place fails the load, never the run.

### Steps

| Step | Does |
|---|---|
| `command: {cmd, as?, wait?, with?, result?, error?}` | Tells the driver to run `cmd`. With `wait` (the default) it waits for the answer and matches `result` (or `error`, the error the driver reports). Without, `as` names it for a later `completes`. |
| `completes: {command, result?, error?}` | Waits for a command that was started with `wait: false`. |
| `accept: {rpc, as, connection?, headers?, request?}` | Waits for the next rpc of that kind the client opened and names it. `rpc` is `Invoke`, `Attach`, `Cancel`, `GetCall`, `Session` or `Token`. `headers` are matched with the pseudo-headers (`:path`, `:method`, `:authority`); `connection` is the number of the connection (1, 2, …, in the order they were made); `request` is the one message of a unary rpc, or `{form: …}`, `{json: …}` or `{raw: …}` for a token request. |
| `expect: {from, frame}` or `{from, end}` | The next frame the client sent on a stream, matched against the pattern, or how it ended its half: `half_close`, `reset` or `reset:CODE`. An end is waited for by kind, so a step that asks for a reset is not answered by a half-close that came first; a client that half-closed and then reset fails the step with `the client half-closed, then reset (CODE)`, in every run and whichever order the two frames arrived in. A step that asks for an end fails if the client sent a frame no step read. |
| `send: {to, frame}` | A frame the node writes on a streaming rpc. |
| `reply: {to, message}` or `{to, http_status, body}` | The one answer of a unary rpc, or of a token request. |
| `finish: {stream, status?, message?}` | Ends a stream with a gRPC status (`OK` by default). |
| `reset: {stream, code}` | `RST_STREAM` with an HTTP/2 error code by name. |
| `go_away: {connection, graceful?, code?}` | `GOAWAY`: graceful by default; with `code` it is abrupt with that code. |
| `hangup: {connection}` | Drops the connection without a word. |
| `connections: accept \| refuse \| closed` | Whether the node takes the connections it is offered: `refuse` takes each TCP connection and drops it, `closed` stops listening for good (the operating system refuses). |
| `counted: {connections?, refused?, exchanges?}` | Patterns matched against the counts the node has at that moment. |
| `until: {connections?, refused?, exchanges?}` | Waits until the node has counted at least that many. |
| `expect_none: {after, rpc \| stream}` | An absence: no rpc of that kind is waiting unaccepted, or nothing is unread on that stream. |

Any step can carry `label: name`, which `expect_none.after` refers to.

### Frames and patterns

Frames are written in the protobuf JSON mapping with proto field names: `call_id`, not `callId`; 64-bit integers
as strings; enums by name; durations as `5s`; bytes as base64 (`{$utf8: text}` says it in text). A frame
the node reads is turned into that JSON with every default present, so a pattern can say `cancel_requested: false`.
A frame the scenario writes may leave out any field.

YAML reads `YES`, `NO`, `ON`, `OFF` and `NULL` as other types. Quote the values of those enums:
`executed: 'YES'`.

A pattern is a value that must equal what arrived, an object matching by the keys it names (others may be
there), or one of these:

| Pattern | Matches |
|---|---|
| `"$name"` | anything; binds `name` once, and a later `"$name"` must agree. A failed match binds nothing. `"$$x"` is the literal `$x`. |
| `{$any: true}` / `{$absent: true}` | any value / no such field (null counts as absent) |
| `{$uuid: true}`, `{$regex: '…'}` | a UUID, a string matching the regular expression |
| `{$eq: x}`, `{$ne}`, `{$lt}`, `{$le}`, `{$gt}`, `{$ge}` | comparisons of numbers and durations, exactly (the operand may be a capture) |
| `{$one_of: [..]}` | one of the values |
| `{$csv_set: [..]}`, `{$csv_superset: [..]}` | a comma separated string with exactly / at least those items, in any order |
| `{$exact: {..}}` | an object with exactly those keys |
| `{$each: p}`, `{$len: n}` | every item of an array matches `p`; the array has `n` items |
| `{$set: [p, …]}` | an array of exactly that many items in any order, each pattern matching a distinct item (what a protocol calls a set: capabilities) |
| `{$utf8: text}` | base64 bytes of the text |

A frame the node **sends** (a `send`, a `reply` message, and the client frames of the selftest driver's
`raw_invoke`) may also say what a conformant node never does, with two forms that stand in place of a field's value
and are meant to look out of place:

| Form | Writes |
|---|---|
| `{$raw_enum: N}` | on an enum field, the whole number `N` (32 bits, negative allowed) that the proto does not name: `code: {$raw_enum: 99}`. It is the only way to write such a number: a bare number on an enum field is refused. It is also written on an element of a repeated field and on a value of a map: `attempts: [{state: {$raw_enum: 9}}]` |
| `{$unset: true}` | on a field with presence (a message, a member of a oneof, an `optional` scalar), the field left out. It is the same bytes as leaving the key out and exists to state the intent: `outcome: {$unset: true}` leaves a message absent where `outcome: {}` is present, `final: {$unset: true}` leaves the oneof unset, `percent: {$unset: true}` leaves an `optional` scalar absent where `percent: 0` sends zero |

What each changes on the wire: `$raw_enum` writes one varint with the number as given (a negative number is a
ten-byte varint), which a name cannot. `$unset` writes nothing, as omitting the key does; it changes nothing on the
wire and says why the key is not there. On a field with no presence (a scalar or an enum that is not `optional`, a
repeated field) unset, the default and leaving the key out are the same bytes, and the field reads back as its
default and never as `$absent`.

Everything a scenario writes is checked when it loads, naming the path of the field, and the runner sends what the
load accepted: a field the message does not have (by its proto name or its JSON name); a bare number on an enum
field, which names the value to write where the enum has one and `{$raw_enum: N}` where it has none; a string on an
enum field that is not one of its names (a `$`-capture is filled later and is left alone); `$raw_enum` on a field
that is no enum, on a whole repeated field, on a number the enum names (write the name; that includes 0 while the
enum names it), on anything but one whole number of 32 bits, or with another key beside it; `$unset` on a field with
no presence (write its default or leave the key out), on an element of a list or a value of a map, with anything
but `true`, or with another key beside it. A map's keys are never forms: a key spelt `$unset` is a key. The body of
a token `reply` is literal JSON and takes neither form. Neither form is a pattern: a frame the scenario reads is
matched as before, where an enum number the proto does not name reads back as that number and a field with no
presence left unset as its default.

Values bound by a capture are used in later steps as templates: `send: {frame: {accepted: {call_id: $id}}}`.

The runner binds three captures before the first step, from the `sdk` of the driver's ready line
(`<name>/<version>`): `$driver_sdk` (`<name>`, what Hello.sdk carries), `$driver_sdk_version` and
`$driver_sdk_header` (`<name>/<version>`, the value of the `ostrel-sdk` header). A scenario names the identity of the
SDK under test with them and never with a literal, so that every port passes it.

### What fails a scenario besides a step

After the last step the node's run ends, the driver is told to quit, and everything the clients wrote is read.
The scenario fails on: an rpc nobody accepted, a frame, half-close or reset on an accepted stream nobody read, a path
the node does not serve, anything the driver wrote outside the protocol, or a driver that exited abnormally.
What the node itself does to a connection (`go_away`, `hangup`) or after the run has ended is never recorded as
the client's.

### Absences

A negative is read only after the opposite had its chance: `expect_none.after` names a step that waits for
something the client does (an `accept`, `expect`, `completes` or `until`); a label on any other step is refused when
the scenario loads. Across connections nothing orders the arrival of what two clients sent, so a scenario that
reads an absence of another connection first waits on `until: {exchanges: n}`.

No scenario waits for a time to pass. A step that waits for something that never comes fails after a bound that
decides only how soon the failure is reported (`--bound-seconds`, 30 by default).

### Recorded frame sequences

A scenario is the recording of a conversation: the `accept`, `expect`, `send`, `reply`, `finish`, `reset` and
`go_away` steps in order, each frame in the JSON mapping above. A conversation seen on a wire (a Rust test, a
gateway log) becomes a scenario by writing its frames in order, the client's as `expect`, the node's as `send`.
There is no second format. Why: ADR 0920.

## The time seam a port needs

A port that sleeps on a real clock cannot be ordered: the scenarios would wait for a keepalive silence in real
time. A port therefore reads time through one seam, as the Rust SDK does (ADR 0228), and the driver fills it
with a manual clock:

- Every timer of the SDK has a name (the Rust SDK's are `sdk-keepalive-silence`, `sdk-detach-grace`,
  `sdk-call-deadline`, `sdk-resubmission-window`, `sdk-resubmission-backoff`, `sdk-reattach-backoff`,
  `sdk-reattach-deadline`, `sdk-token-request`, `sdk-session-heartbeat`, `sdk-session-progress`,
  `sdk-session-drain`, `sdk-session-settle`, `sdk-reconnect-backoff`, `sdk-reconnect-deadline`,
  `sdk-handler-deadline`, … a port uses the same names).
- The seam gives a monotonic reading, a wall reading and `sleep_until(name, moment)`. The sleep is lazy: nothing
  is registered before it is first polled.
- The driver's manual clock stands still until the `advance` command moves it, and then wakes every timer it
  reaches and answers once each of them has ended or been dropped. It counts, per name, the waits that began, that
  are asleep and that ended.
- `asleep` completes once `count` timers of that name are asleep, however long ago each began, or `count` began
  since the last `advance` and none is asleep (a wait whose draw was zero is never asleep), so a scenario orders
  its `advance` on a condition and never on a delay.
- What a scenario proves after an `advance` it proves from `waits`: the `ended` count of a timer that has not
  fired is absent. A bound is proven from both sides: advance one millisecond short of it and read that the timer
  has not ended, then advance the last millisecond and read what follows.
- The jitter of a back-off is drawn from a fixed value the scenario sets with `jitter`, so the instant a back-off
  ends is a number the scenario can name.
- Nothing else in the port may read a clock or sleep.

`PROTOCOL.md` gives the commands. The runner itself never waits on time and is never moved by it.

## What a port reads of a number it cannot name

The scenarios that write an enum number the proto does not name, or a zero value, assert one reading per enum on all
four ports, and none is left to a language's habit. The readings are the table in
[vocabulary.md](vocabulary.md#what-a-port-reads-of-a-number-it-cannot-name); a new port implements them before it is
asked to pass the scenarios, and a new enum a port decodes gets its scenario with its reading.

## The scenarios

Every port passes all of them. `name`: what it pins.

### caller

- `a_branch_whose_executed_is_a_number_the_sdk_does_not_know_is_reported_unspecified_and_never_unknown`: a branch whose executed number this SDK does not know, listed after a readable one, is reported EXECUTED_UNSPECIFIED and never UNKNOWN
- `a_branch_received_before_the_final_with_an_outcome_code_this_sdk_does_not_know_ends_that_branch_internal_and_no_other`: a branch frame received before the Final whose outcome code is none this SDK knows, between two readable ones, is read as that branch ended INTERNAL with the execution unknown, and the other branches are read as they were sent
- `a_branch_with_an_outcome_code_this_sdk_does_not_know_ends_that_branch_internal_and_no_other`: a Final that lists a branch whose outcome code is none this SDK knows, between two readable ones, ends that branch INTERNAL with the execution unknown and changes neither the other branches nor the outcome of the call
- `a_broadcast_attach_lists_the_broadcast_capability_and_collects_every_branch`: attaching to a Broadcast opens an Attach that lists broadcast and ends with every branch of its Final
- `a_broadcast_lists_the_broadcast_capability_and_yields_each_branch_as_it_ends`: a Broadcast opens an Invoke that also lists broadcast, yields a branch when its frame arrives, and collects every branch the Final lists
- `a_broadcast_whose_final_was_too_large_ends_responder_failed_payload_too_large_with_every_branch`: the Final of a Broadcast the node could not carry whole is RESPONDER_FAILED with the detail code PAYLOAD_TOO_LARGE and the outcome of every branch, which the caller reads as such
- `a_final_with_an_outcome_code_this_sdk_does_not_know_is_a_protocol_violation`: a Final whose outcome code is none this SDK knows ends the call INTERNAL with the execution unknown, and is never read as a success or a failure the node chose
- `a_call_carries_the_trace_context_of_its_caller_in_its_header`: the trace id, trace state and baggage of the context the caller is in reach the call header, the baggage percent-encoded
- `a_call_carries_the_user_group_metadata_type_and_timeout_it_names_in_its_header`: the user token, target group, metadata, request type name and timeout a caller gives a call are the fields of its header, and a call that names none sends none of them
- `a_call_made_outside_any_trace_sends_no_trace_context`: a call made where the application has no trace context and no baggage sends none
- `a_cancel_reason_over_256_characters_is_refused_before_anything_is_sent`: a reason longer than the node keeps is refused by the SDK and nothing is written on the stream
- `a_cancel_the_node_refuses_as_an_unsupported_sdk_fails_the_command_and_is_not_sent_again`: a Cancel the node answers FAILED_PRECONDITION, as it refuses an SDK below its window, fails the command with an rpc error and is not sent again
- `a_channel_numbers_the_items_of_each_direction_from_one`: a channel sends its items from 1 and half-closes one past the last while the items it receives are granted back one by one
- `a_final_whose_executed_is_a_number_the_sdk_does_not_know_is_reported_unspecified_and_never_unknown`: an executed number this SDK does not know is reported EXECUTED_UNSPECIFIED, the absence of an answer, and never UNKNOWN, which is the node saying the handler may have run
- `a_final_whose_executed_is_negative_is_reported_unspecified_and_never_unknown`: a negative executed number is reported EXECUTED_UNSPECIFIED and never UNKNOWN
- `a_final_whose_executed_is_unspecified_is_reported_unspecified_and_never_unknown`: EXECUTED_UNSPECIFIED, the absence of an answer, is reported as such and never as UNKNOWN
- `a_final_with_a_negative_outcome_code_is_a_protocol_violation`: a Final whose outcome code is a negative number ends the call INTERNAL with the execution unknown
- `a_final_with_the_unspecified_outcome_code_is_a_protocol_violation`: a Final whose outcome code is OUTCOME_CODE_UNSPECIFIED ends the call INTERNAL with the execution unknown, whatever executed says
- `a_generated_key_is_the_same_on_every_submission`: a key the SDK generates for a call that needs one is made once and reused on each submission
- `a_key_the_caller_names_on_an_op_that_requires_a_key_is_kept_and_the_call_is_submitted_again_with_it`: on an op that requires a key in the header, a key the caller names is sent as it is and the call is submitted again with it after a break before Accepted
- `a_goaway_proves_nothing_so_an_unkeyed_call_is_not_sent_again`: a GOAWAY that ends the connection does not prove the request was not read: an unkeyed call ends UNAVAILABLE, executed UNKNOWN
- `a_node_that_drops_every_connection_ends_the_call_unavailable_and_reads_nothing`: when every connection the node is offered is dropped the call ends UNAVAILABLE, no frame of it reaches the node, and it was sent at most twice
- `a_node_that_is_not_listening_ends_the_call_unavailable_with_nothing_executed`: a connection the operating system refuses ends the call UNAVAILABLE without ever telling the caller it ran, and the node, which was never reached, counted nothing
- `a_re_attach_names_no_user_whatever_the_call_was_made_on_behalf_of`: a call made on behalf of a user that is re-attached after a break sends an Attach whose header names no user: the client that created the call may always attach
- `a_refused_stream_is_sent_again_on_a_connection_of_its_own_whatever_the_call`: a stream the node refuses REFUSED_STREAM proves the request was never read, so any call is sent once more on a new connection
- `a_stream_refused_twice_is_sent_only_once_more`: a stream refused REFUSED_STREAM is sent once more and a second refusal of that submission ends the call UNAVAILABLE, with nothing sent a third time
- `a_refused_stream_resend_is_not_one_of_the_four_submissions`: a stream refused REFUSED_STREAM and sent again does not use up one of the four submissions of a keyed call: five Invoke streams are opened, then the call ends UNAVAILABLE
- `a_request_stream_lists_only_streams_leaves_its_grant_to_the_policy_and_grants_credit_back_per_item_taken`: a request-stream lists only streams, leaves its initial grants at zero for the policy window, and grants one item and its bytes back when the consumer takes an item
- `a_second_unauthenticated_reaches_the_caller`: an UNAUTHENTICATED answer after one renewal is not retried or renewed again: the call ends UNAVAILABLE with the execution unknown
- `a_send_without_credit_writes_nothing_and_fails_when_the_call_ends`: an item beyond the grant of Accepted is not written, and the send fails once the call ends
- `an_item_waits_for_the_bytes_it_needs_and_is_written_when_a_credit_adds_them`: an item of three bytes waits while two bytes of grant are left, and is written once a credit of one more byte arrives
- `an_item_the_byte_grant_does_not_cover_is_not_written_whatever_the_items_left`: an item of three bytes is not written when two bytes of grant are left, though items of grant are left, and the send fails when the call ends
- `a_sender_dropped_unclosed_cancels_the_call`: an item sender dropped before it was closed writes a cancel on the stream
- `a_state_the_sdk_does_not_know_is_a_protocol_violation_and_never_a_value`: a status with a state number this SDK does not know is refused as a protocol violation
- `a_stream_request_numbers_its_items_from_one_waits_for_credit_and_half_closes_one_past_the_last`: a stream-request sends items 1 and 2 against a grant of two, the third only once credits arrive, and half-closes at 4
- `a_stream_request_that_sent_no_item_half_closes_at_one`: a stream-request closed before any item half-closes at sequence 1
- `a_stream_that_breaks_ends_stream_interrupted_and_is_never_started_again`: a streaming call whose stream closes with UNAVAILABLE ends STREAM_INTERRUPTED and the SDK opens neither Invoke nor Attach again
- `a_stream_that_is_silent_for_three_intervals_before_accepted_ends_the_keyed_call_and_is_not_sent_again`: a keyed call whose stream the node answered with keepalives only is ended UNAVAILABLE with the execution unknown once three intervals of the default pass in silence, and is not submitted again
- `a_token_endpoint_that_answers_nothing_is_given_up_after_the_bound_of_a_request`: an unanswered token request is bounded by its own wait and ends the connect with an error
- `a_token_response_without_expires_in_is_malformed`: a token response that does not say how long the token lives is refused
- `an_accepted_that_marks_the_call_deprecated_reaches_the_caller`: Accepted.deprecated is surfaced on the handle of the call
- `an_attach_carries_the_trace_context_of_its_caller_in_its_header`: the trace id of the context the caller is in reaches the header of an Attach
- `an_sdk_the_node_does_not_support_ends_rejected_sdk_unsupported_and_is_not_sent_again`: a call the node refuses REJECTED/SDK_UNSUPPORTED ends so, executed NO, and is not submitted again
- `attach_names_the_call_and_the_op_it_expects`: an attach by call id sends the call id and the op the caller expects, which a node refuses another op for
- `attach_refused_for_another_op_surfaces_the_conflict`: a node that refuses an attach naming another op says IDEMPOTENCY_CONFLICT with ATTACH_OP_MISMATCH, executed NO, and the caller reads it as it is
- `attach_without_an_op_names_none`: an attach that expects no op sends no expected op, and carries the timeout it was given
- `call_is_accepted_and_answered`: a request-response call opens an Invoke with the SDK identity, the token and the capabilities of a caller, and ends with the response of the Final frame
- `cancel_by_call_id_is_the_cancel_rpc_with_the_reason`: cancelling a call by its id sends the Cancel rpc with the call id and the reason, and returns the status it answers
- `cancel_by_key_is_the_cancel_rpc_with_the_key_selector`: cancelling by op and key sends the Cancel rpc with the key selector
- `cancel_of_a_handle_is_the_cancel_rpc_while_the_stream_stays_open`: cancelling the handle of a running call sends the Cancel rpc and leaves the call stream to carry the outcome
- `cancel_of_a_stream_request_is_the_cancel_rpc_with_the_reason_and_the_response_ends_cancelled`: cancelling a stream-request by its call id is the Cancel rpc with the reason, and its response reads how the call ended
- `cancel_of_a_request_stream_is_the_cancel_rpc_with_the_reason_and_the_items_end_cancelled`: cancelling a request-stream by its call id is the Cancel rpc with the reason, the stream goes on to read how the call ended
- `detach_gives_the_node_five_seconds_to_close_the_stream`: a detach whose stream the node does not close returns once the grace has passed
- `detach_writes_a_detach_frame_and_ends_when_the_stream_closes`: detaching writes a Detach frame and returns once the node closed the stream
- `moved_before_accepted_ends_an_unkeyed_call_unavailable`: a Moved before Accepted of a call that is not keyed is not followed by a submission
- `moved_before_accepted_is_a_break_for_a_keyed_call`: a Moved before Accepted is read as a break and a keyed call is submitted again
- `progress_frames_reach_the_observer_of_a_result`: a Progress frame reaches the observer given with the result
- `reattach_after_a_break_after_accepted`: a stream that breaks after Accepted is re-attached by the call id with the time left to the original deadline, and the call ends with what the attachment says
- `reattach_after_moved_after_accepted`: a Moved after Accepted ends the stream and the call is re-attached by its id
- `reattach_backs_off_and_the_window_is_not_reset_while_one_result_waits`: each re-attach waits within a window that doubles with every break, and a re-attach that was accepted does not reset it
- `reattach_out_of_time_ends_deadline_exceeded_with_the_execution_unknown`: a call that cannot be re-attached before its deadline ends DEADLINE_EXCEEDED, executed UNKNOWN
- `reattach_of_a_call_the_node_no_longer_has_ends_rejected_not_found`: a re-attach of a call whose record is gone is answered by a Final REJECTED/NOT_FOUND, which ends the call as it says, and is not tried again
- `reattach_of_a_call_whose_result_expired_ends_result_expired`: a re-attach of a call that ended and whose result the node no longer retains is answered by a Final RESULT_EXPIRED, which ends the call as it says
- `resubmission_of_a_call_keyed_by_its_request_sends_no_key_header`: a call whose key is a field of the request is submitted again without a key in the header
- `resubmission_of_a_call_with_a_key_the_contract_does_not_deduplicate_on_is_none`: naming a key does not make a call keyed: a break before Accepted ends it UNAVAILABLE, executed UNKNOWN
- `resubmission_of_a_call_with_no_key_is_none`: a call without a key is never submitted again
- `a_header_keyed_call_that_names_no_key_is_not_submitted_again`: a call of an op that deduplicates on the header key but names none is a call the node cannot recognise again when no generated key exists: it is not submitted again
- `resubmission_of_a_keyed_call_after_a_break_before_accepted`: a call the contract marks as keyed is submitted again with the same key and client request id when its stream breaks before Accepted
- `resubmission_stops_after_four_submissions`: a keyed call whose stream breaks before Accepted four times ends UNAVAILABLE with the execution UNKNOWN and is not submitted a fifth time
- `a_keyed_call_reaches_the_node_at_most_twelve_times`: four submissions each refused UNAUTHENTICATED once, then refused REFUSED_STREAM once, then broken, are twelve sendings and four token renewals, and no thirteenth
- `a_rejection_whose_reason_is_a_number_the_sdk_does_not_know_is_rejected_with_no_reason`: a REJECTED outcome whose reject reason number this SDK does not know ends REJECTED with the reason UNSPECIFIED and keeps the code and the executed the node gave
- `a_rejection_whose_reason_is_unspecified_is_rejected_with_no_reason`: a REJECTED outcome whose reject reason is REJECT_REASON_UNSPECIFIED ends REJECTED with the reason UNSPECIFIED
- `resubmission_waits_a_doubling_window_between_submissions`: each submission after a break waits within a window that doubles with every break, and a submission is not made before the wait is over
- `a_resubmission_is_made_only_within_the_timeout_of_the_call`: a keyed call with a short timeout is submitted again with the time it has left and ends DEADLINE_EXCEEDED when the back-off would pass its timeout
- `a_resubmission_is_made_only_within_sixty_seconds_of_the_first_submission`: a keyed call whose first submission breaks before Accepted is submitted again when that is 59.999 s after it began, and is not when it is 60 s after
- `a_status_whose_outcome_code_is_a_number_the_sdk_does_not_know_is_read_as_a_call_that_ended_internal`: a status of a completed call whose outcome code is none this SDK knows is returned with its state, and the call ended INTERNAL with the execution unknown, as for a Final
- `a_status_with_a_negative_state_is_a_protocol_violation`: a status whose state is a negative number is refused as a protocol violation and never read as a state
- `a_status_with_the_unspecified_state_is_a_protocol_violation`: a status whose state is CALL_STATE_UNSPECIFIED is refused as a protocol violation and never read as a state
- `status_asks_for_the_call_and_reads_its_state`: a status read sends the call id and whether the result is wanted and returns the state the node answers
- `the_first_item_of_the_header_is_item_one_and_spends_credit`: an item carried by the call header is item 1, the next sent is 2, and the half-close is 4 after the third
- `three_missed_keepalives_break_the_stream_and_the_call_is_re_attached`: a stream that is silent for three keepalive intervals is broken and the call is attached again
- `token_by_federation_posts_the_assertion_the_platform_projected`: a federated client posts the assertion it reads from its file
- `token_by_private_key_jwt_signs_a_fresh_assertion_naming_the_token_endpoint`: a private_key_jwt client posts a signed assertion and its client id
- `token_is_renewed_at_two_thirds_of_its_lifetime`: a token that lives 300 seconds is used until 200 seconds have passed and renewed before the next call after that
- `unauthenticated_renews_the_token_once_and_starts_the_call_again`: an UNAUTHENTICATED answer to a start renews the token once and the start is sent again with the new one

### responder

- `a_cancel_invocation_stops_the_handler_with_the_reason_and_the_result_is_a_cancel_ack`: CancelInvocation stops the handler as requested with its reason, and the result it returns is a cancel ack
- `a_cancelled_error_returned_with_nothing_asking_for_it_is_sent_as_it_is`: a handler that returns the cancelled error when nothing stopped it has it reported as a cancel ack at once
- `a_channel_handler_writes_its_own_items_and_ends_when_the_caller_half_closes`: a channel numbers the items the handler sends from one and ends with its result after the caller's half-close
- `a_deadline_that_only_the_responder_noticed_holds_the_cancel_until_the_node_asks`: when time_left passes the handler is stopped for its deadline, the cancelled error it returns is not sent, and the attempt stays in flight listed by the heartbeat until the node asks it to stop
- `a_declared_error_is_reported_as_an_app_error_with_its_retryable_flag`: a handler that answers with a declared error has it written as an AppError with its type, payload and retryable flag
- `a_drained_the_responder_never_asked_for_is_a_violation`: Drained on a Session that was not asked to drain ends the responder
- `a_goaway_makes_the_responder_reconnect_after_the_wait_it_names_and_resume`: after GoAway{reconnect_after: 2s} the responder opens no Session until the clock reaches that wait, then resumes the Session it had
- `a_node_that_says_nothing_for_the_lease_ttl_is_left_and_the_session_resumed`: a node that sends no frame for the lease ttl is left: the heartbeats go on until then, and the session is opened again with a resume
- `a_session_nobody_answers_is_given_up_after_a_bound_that_doubles_and_is_opened_again_after_a_wait_that_doubles`: the opening of a session no node answers is given up after 2 s, then 4 s, then 8 s, then 10 s at most, and each is opened again after a wait within a window that doubles
- `an_invocation_with_no_time_left_is_never_stopped_by_a_deadline`: an invocation that names no time left starts no deadline timer, and its handler runs on however far the clock goes until it answers
- `a_half_close_that_is_not_one_past_the_last_item_is_refused_to_the_handler`: a half-close whose sequence is not the one after the last item the node sent stops the handler's reading with an error
- `a_handler_sees_the_call_the_node_describes_and_a_64_bit_attribute_exactly`: the context of a handler carries the call id, key, types, declared errors, tenant, identities with typed attributes, metadata, forwarded token and the trace of the invocation
- `a_handler_that_outlives_the_drain_timeout_is_failed_drain_timeout`: after the drain timeout the running handler is stopped and its attempt reported RESPONDER_FAILED/DRAIN_TIMEOUT, then the registration is given up
- `a_heartbeat_ack_that_asks_for_a_cancel_stops_the_handler_as_requested`: a HeartbeatAck that lists the attempt CANCEL_REQUESTED stops its handler with the reason it gives
- `a_heartbeat_ack_that_says_gone_stops_the_handler_drops_its_result_and_frees_its_credit`: an attempt the node reports GONE is stopped as gone, no result is sent for it and its credit is granted again
- `a_held_cancellation_is_dropped_when_the_node_says_the_attempt_is_gone`: a cancellation held for a deadline only the responder noticed is dropped, with no result, when the node reports the attempt GONE
- `a_node_that_does_not_list_resume_gets_a_new_registration_and_the_result_it_never_acknowledged`: without the resume capability the next Hello carries no resume and a Register again, and a result the node never accepted is sent again once the registration is answered
- `a_resumed_session_lists_a_result_the_node_never_acknowledged_and_sends_it_again_after_registered`: a result written but never acknowledged before the connection dropped is listed as in flight by the resuming Hello and is sent again once the registration is confirmed
- `a_progress_report_over_one_hundred_percent_is_dropped`: a report the node would refuse is not written: the next frame of the attempt is its result
- `a_progress_report_rides_on_a_heartbeat_when_the_node_lists_progress`: ctx.progress is written as a heartbeat that carries only the report, and the result follows
- `a_registration_the_node_refuses_ends_the_responder_with_the_refusal`: a RegisterFailed ends the responder: ready and the run fail with the node's refusal
- `a_request_stream_handler_sends_items_from_one_against_its_credits_and_ends_with_an_empty_result`: a request-stream sends items 1 and 2 against the grant of two, item 3 once the node grants more, writes no half-close and ends with an empty result
- `a_handlers_item_waits_for_the_bytes_it_needs_and_is_written_when_a_stream_credit_adds_them`: a handler's item of three bytes waits while two bytes of the initial grant are left, and is written once a stream credit of one more byte arrives
- `a_heartbeat_ack_that_lists_an_attempt_in_a_state_the_sdk_does_not_know_is_a_violation`: a HeartbeatAck whose second attempt is in a state number this SDK does not know ends the session as a violation, whatever the readable first attempt asks for; that no attempt is acted on is not observable and not asserted
- `a_heartbeat_ack_that_lists_an_attempt_in_the_unspecified_state_is_a_violation`: a HeartbeatAck whose second attempt is in STATE_UNSPECIFIED ends the session as a violation, whatever the readable first attempt asks for; that no attempt is acted on is not observable and not asserted
- `a_registration_refused_for_a_reason_the_sdk_does_not_know_still_ends_the_responder`: a RegisterFailed whose reason names none ends the responder with the refusal, reported with the reason UNSPECIFIED and no other
- `a_registration_refused_with_the_unspecified_reason_still_ends_the_responder`: a RegisterFailed whose reason names none ends the responder with the refusal, reported with the reason UNSPECIFIED and no other
- `an_item_the_byte_grant_of_a_stream_does_not_cover_is_not_written_whatever_the_items_left`: a handler's item of three bytes is not written when two bytes of the initial grant are left, and the handler is stopped by a cancel instead
- `a_result_is_kept_until_it_is_accepted_and_its_credit_is_granted_again_after`: a result is sent once, the attempt stays listed by the heartbeat until the node accepts it, and then the freed credit is granted
- `a_result_the_node_asks_for_again_is_sent_after_a_backoff_that_doubles_and_not_at_once`: ResultAck{retry} makes the responder wait for sdk-session-result-retry before it sends the result again, 100 ms and then 200 ms, and a result the node finally accepts is never sent again
- `a_result_the_node_refuses_for_good_is_dropped_and_its_credit_granted_again`: ResultAck with accepted false and no retry ends the attempt: the credit is granted again and the heartbeat lists nothing
- `a_resumed_session_names_what_runs_keeps_the_unary_handler_and_holds_no_credit_of_the_old_one`: after the connection drops the Hello resumes the previous Session with its registrations and in-flight attempts, the running unary handler keeps running and its result goes out on the new Session, and the grant counts no credit held
- `a_second_welcome_is_a_violation`: a Welcome after the first ends the responder
- `a_session_lists_drain_ack_progress_resume_and_streams`: the Session rpc and its Hello list the capabilities of a responder, and the rpc carries the token
- `a_session_opens_with_hello_then_register_then_a_grant_of_the_capacity`: the first frame is Hello, a Register carries the group, ops, capacity and labels, and Registered is answered with a grant of the capacity
- `a_session_the_node_refuses_for_good_ends_the_responder_and_is_not_opened_again`: a status the node ends the Session with that no other attempt would change ends the responder, and no second Session is opened
- `a_session_whose_first_frame_is_not_a_welcome_ends_the_responder`: anything but a Welcome as the first frame of the node ends the responder
- `a_shutdown_drains_waits_for_drained_runs_what_arrives_before_it_and_grants_nothing`: shutdown writes Drain, an invocation that arrives before Drained still runs, no credit is granted, and Deregister follows Drained
- `a_stream_end_whose_code_is_a_number_the_sdk_does_not_know_stops_the_handler_as_a_broken_stream`: a StreamEnd whose outcome code names none stops the handler, which is told the stream broke (STREAM_INTERRUPTED), and the attempt ends with a cancel ack
- `a_stream_end_whose_code_is_unspecified_stops_the_handler_as_a_broken_stream`: a StreamEnd whose outcome code names none stops the handler, which is told the stream broke (STREAM_INTERRUPTED), and the attempt ends with a cancel ack
- `a_stream_request_handler_grants_credit_back_for_each_item_it_takes_and_answers_when_the_caller_half_closes`: a stream-request grants one item and its bytes back for each item the handler takes, and answers with its result after the half-close one past the last item
- `a_stream_the_node_ends_stops_the_streaming_handler_and_is_answered_with_a_cancel_ack`: StreamEnd stops the handler reading the caller's items, with the outcome the node gave, and the attempt ends with a cancel ack
- `a_streaming_handler_is_stopped_and_forgotten_when_the_session_is_lost`: when the connection drops, a streaming handler is stopped as session lost and its attempt is neither resumed nor reported
- `a_token_the_client_renewed_is_pushed_to_the_session_with_reauth`: once the client token is renewed the next heartbeat tick sends ReAuth with it, and ReAuthOk is read
- `a_traceparent_that_is_not_valid_starts_a_new_trace_and_the_attempt_still_runs`: an invocation whose traceparent is not a valid version 00 one is served, and the handler is in no trace
- `a_welcome_that_lists_an_attempt_as_gone_stops_its_handler_and_never_sends_its_result`: an attempt Welcome.gone names is stopped as gone, its result is never sent and its credit is granted again
- `a_welcome_that_marks_the_sdk_deprecated_still_registers_and_serves`: a Welcome with sdk_status DEPRECATED changes nothing the responder does
- `a_welcome_whose_sdk_status_is_a_number_the_sdk_does_not_know_still_registers_and_serves`: a Welcome whose sdk_status names no status still registers and serves; that no deprecation warning is logged is not observable and is not asserted
- `a_welcome_whose_sdk_status_is_unspecified_still_registers_and_serves`: a Welcome whose sdk_status names no status still registers and serves; that no deprecation warning is logged is not observable and is not asserted
- `an_error_the_op_does_not_declare_is_reported_with_the_fixed_text_and_never_the_handlers`: an undeclared failure and a panic are reported RESPONDER_FAILED with the runtime's own detail, and nothing the handler knew reaches a frame
- `an_invocation_is_charged_to_the_registration_it_names`: one op served by two registrations: each is registered and granted its own capacity, and an attempt claimed through the second frees the credit of the second
- `an_invocation_that_names_a_registration_the_responder_does_not_hold_fails_that_attempt_only`: an unknown reg_id fails that attempt RESPONDER_FAILED and the Session goes on serving what the node sends next
- `an_invocation_the_node_sends_without_a_credit_ends_the_responder_with_a_violation`: an invocation beyond what the responder granted is a violation of the node and ends the responder
- `an_invocation_whose_exchange_pattern_is_a_number_the_sdk_does_not_know_fails_that_attempt_only`: an invocation whose exchange pattern names none is never run as a unary call: that attempt fails, as every invocation the responder cannot read does, and the next invocation is served
- `an_invocation_whose_exchange_pattern_is_unspecified_fails_that_attempt_only`: an invocation whose exchange pattern names none is never run as a unary call: that attempt fails, as every invocation the responder cannot read does, and the next invocation is served
- `an_item_beyond_the_most_items_the_op_allows_is_refused_before_it_is_written`: after max_items items the next one is not written: items 1 and 2 are sent, the third send fails and the attempt ends cancelled
- `an_item_over_the_largest_the_op_allows_is_refused_before_it_is_written`: an item over max_item_bytes is not written: the handler's send fails and the attempt ends cancelled
- `progress_is_not_written_to_a_node_that_does_not_list_it`: a node that lists no progress is sent none: the next frame of the attempt is its result
- `the_credits_granted_are_the_capacity_less_what_runs_and_what_the_node_holds`: with a capacity of three and two attempts running the next grant is the one credit the capacity leaves, written when an attempt is accepted
- `the_first_item_a_stream_request_carries_in_its_invocation_is_item_one`: a payload on the invocation of a stream-request is item 1, so the next item is 2 and the half-close is 3
- `the_heartbeat_comes_every_interval_and_lists_what_runs`: a heartbeat is written each time the heartbeat interval passes on the clock and lists every attempt not yet accepted
- `the_hello_and_the_header_of_a_session_name_the_same_sdk_and_version`: the ostrel-sdk header of the Session rpc and the Hello name the same SDK and the same version
- `without_drain_ack_a_shutdown_deregisters_at_once`: a node that does not list drain_ack is never waited for: Drain, then Deregister when nothing runs
