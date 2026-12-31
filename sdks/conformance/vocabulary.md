# The commands of the driver

A driver is written from this document and `PROTOCOL.md` alone. Every command is a JSON line `{"id", "cmd", …arguments}`
and is answered with `{"id", "ok": <result>}` or `{"id", "err": <error>}`. The time commands (`advance`, `asleep`,
`waits`, `jitter`) are in `PROTOCOL.md`. A command that is not listed here, or an argument a command does not list,
is answered `err` with kind `unknown_command` (for a command) and with kind `argument` (for an argument), whose message
names the argument and the command; `id`, `cmd` and `trace` are listed for every command. Text arguments and
results are UTF-8; a port that cannot hold a payload as text does not belong to this vocabulary.

## Conventions

- **Names.** `handle`, `stream`, `serve` and `gate` are names a scenario chooses; the driver keeps a table of them.
  Using a name before it was made, or after the command that consumes it, is `err` kind `argument`.
- **Order.** A driver may run the commands on streams, senders and broadcasts (`open_stream` to `cancel_stream`,
  `start_broadcast`, `attach_broadcast`, `next_branch` and `collect_broadcast`) one at a time: no scenario starts one while another still waits.
- **Enum values** (`code`, `executed`, `reject_reason`, `state`) are the upper-snake names of the proto values without
  the enum's own prefix where the proto has one (`ostrel/gateway/v1/gateway.proto`): `UNAVAILABLE`, `RESPONDER_FAILED`,
  `YES`, `NO`, `UNKNOWN`, `RUNNING`. A failure that carries no reject reason names
  it `UNSPECIFIED` (not the proto's `REJECT_REASON_UNSPECIFIED`).
- **Durations** are whole milliseconds in `…_ms` arguments; the node's own durations are never read by a driver.
- **Errors.** `err` is `{kind, message}`; `message` is for a person and is never compared. The kinds:

  | Kind | When |
  |---|---|
  | `argument` | the SDK refused an argument before anything was sent (a missing or ill-typed argument, an op name that does not parse, a timeout out of range, a cancel reason over 256 characters, an unknown name), whichever command carried it |
  | `unknown_command` | the command is not in this vocabulary |
  | `not_connected` | a command that needs the client ran before `connect` |
  | `connect`, `config` | `connect` could not build or reach the client; `config` is the environment being unreadable |
  | `handlers` | the responder's handlers could not be built |
  | `rpc` | a `cancel`, `cancel_stream`, `cancel_call`, `cancel_by_key` or `status` was sent and failed |
  | `send` | an item could not be sent: the call ended, or the SDK refused the item (more items or bytes than the op allows) |
  | `serve` | a responder ended with an error, or never became ready; when the node refused a registration the error also carries `reject_reason`, the reason the SDK reports for it (`UNSPECIFIED` for a reason it cannot name) |

  A command that starts a call and fails to start (`start`, `attach`, `open_stream`, `start_broadcast`,
  `attach_broadcast`) answers `err` with a **failure** (below), which has no `kind`.

## Shapes a result is made of

| Name | Shape |
|---|---|
| completion | exactly one of `{"response": text}`, `{"declared": declared}` or `{"failed": failure}` |
| declared | `{type, payload, retryable, message, executed}`: the declared error's type name, its payload as text, whether it may be retried, its message (`""` when none) and `executed` |
| failure | `{code, executed, reject_reason, detail, detail_code, attempts, retry_after_ms}`: `detail` and `detail_code` are `""` when the node sent none, `attempts` a number (0 when the SDK did not count), `retry_after_ms` a number or `null` |
| snapshot | `{call_id, op, state, cancel_requested, completion}`: `cancel_requested` a boolean; `completion` a completion when the node returned the result, otherwise `null` |
| branch | `{group, completion}` |
| attribute | `{type, value}` where `type` is `int` (`value` is the **decimal string** of the 64-bit integer), `bool`, `string` or `string_list` (`value` an array of text) |
| identity | `{id, labels: {name: text}, attributes: {name: attribute}}`; `attributes` is `{}` when the identity has none |

## Connecting

The driver announces its SDK on the ready line as `<name>/<version>`. The name and version must be exactly what the SDK writes in `Hello.sdk`, `Hello.sdk_version` and the `ostrel-sdk` header (`<name>/<version>`): the scenarios bind them from the ready line and compare.

A driver connects once: it holds one client, and every other command uses it. A command that needs it before
`connect` answered is `err` kind `not_connected`.

| Command | Arguments | Answers |
|---|---|---|
| `connect` | `assertion?`, `client_id?` | `{"connected": true}` once the client exists and holds its first token (the token request is made during `connect`). Without `assertion` the client is configured from the environment: `OSTREL_ENDPOINT`, `OSTREL_TOKEN_ENDPOINT`, `OSTREL_AUTH` (`client_secret`, `private_key_jwt` or `federation`) and the credentials the scenario's `driver_env` names (`OSTREL_CLIENT_ID`, `OSTREL_CLIENT_SECRET`, `OSTREL_PRIVATE_KEY`). With `assertion` the text is written to a file of the driver's own, and the client authenticates by federation with that file and `client_id`. The client is built on the manual clock, with a reconnect back-off drawn by the `jitter` value. A token request that fails or is never answered is `err` kind `connect` |

## Any command

`trace` (optional, on any command): `{traceparent, tracestate?, baggage?}`. The command runs inside the remote span and
the baggage it names, as an application that is itself being traced would call the SDK. `traceparent` is the W3C
text; `baggage` is the W3C baggage header text (`k=v,k2=v2`, values percent-encoded). A command without `trace` runs
in no trace.

## The caller

A **call** is built from these arguments, which `call`, `start`, `open_stream`, `start_broadcast` and the
streaming commands share:

| Argument | Meaning |
|---|---|
| `op` | the op name, `package.Service/Method`; required |
| `payload?` | the request, as text; absent is empty |
| `opening?` | `true`: a call opened without a request payload, for a streaming op whose items are sent afterwards |
| `first_item?` | text: the first request item, carried by the call header itself (it is item 1 and spends credit) |
| `timeout_ms?` | the call's timeout; absent is the SDK's default |
| `key?` | the idempotency key the caller names; the header carries it as `idempotency_key` whatever `dedup` is |
| `dedup?` | how the op's contract treats the key; stands in for the marking generated stubs put on a call, see below |
| `user_token?` | text: the token of the user the call is made on behalf of (header field `on_behalf_of`) |
| `target_group?` | text: the responder group the call is addressed to (header field `target_group`) |
| `metadata?` | object name → text: the custom metadata of the call (header field `metadata`) |
| `request_type?` | text: the name of the request message type (header field `type_name`) |

`dedup` is the one thing a hand-built call cannot know, and generated code would know from the contract:

| `dedup` | The op's contract | What the SDK does |
|---|---|---|
| absent | does not deduplicate on a key | a `key`, if named, is still sent, but the call is **never submitted again** after a break before Accepted |
| `header` | deduplicates on the `idempotency_key` header | with a non-empty `key` the call may be submitted again, with the same key and `client_request_id` |
| `generated` | requires a key in the header | the SDK makes a random key once if the call names none, and the call may be submitted again with it; a named `key` is kept |
| `request` | takes its key from a field of the request | no key is sent in the header; the call may be submitted again |

| Command | Arguments | Answers |
|---|---|---|
| `call` | a call | `{"completion": completion}` after the call ends; never `err` for a call that ended (a failure is a completion) |
| `start` | a call, `handle` | `{"started": {call_id, attached, deprecated}}` once Accepted was read, and keeps the handle; or `{"ended": completion}` when the call ended before it was running. `attached` says the handle came from an attach, `deprecated` is `Accepted.deprecated` |
| `attach` | `call_id`, `handle`, `timeout_ms?`, `expecting?` | as `start`. `timeout_ms` is the timeout the Attach header carries (absent: the SDK's default); `expecting` is an op name the caller expects the call to be (absent: none is sent) |
| `result` | `handle`, `progress?` | `{"completion": completion}`; with `progress: true` also `"progress": [{percent, message}]`, one per Progress frame in order (`percent` a number, or `null` when the Progress frame carried no percent); consumes the handle |
| `cancel` | `handle`, `reason?` | `{"snapshot": snapshot}`; the handle stays. A reason over 256 characters is `err` kind `argument` and nothing is sent |
| `detach` | `handle` | `{"detached": true}`; consumes the handle |
| `cancel_call` | `call_id`, `reason?` | `{"snapshot": snapshot}` |
| `cancel_by_key` | `op`, `key`, `reason?` | `{"snapshot": snapshot}` |
| `status` | `call_id`, `with_result?` | `{"snapshot": snapshot}`; `with_result: true` asks the node for the result as well |

## Broadcast

| Command | Arguments | Answers |
|---|---|---|
| `start_broadcast` | a call, `handle` | `{"started": {call_id}}` |
| `attach_broadcast` | `call_id`, `handle` | `{"started": {call_id}}`, `call_id` `null` when the Broadcast had ended |
| `next_branch` | `handle` | `{"branch": branch}`, or `{"branch": null}` once there are no more |
| `collect_broadcast` | `handle` | `{"collected": {outcome: completion, branches: [branch]}}`; consumes the handle |

## Streaming calls

`pattern` is `request_stream` (one request, many responses), `stream_request` (many requests, one response) or
`channel` (both); `stream` names the stream in later commands.

| Command | Arguments | Answers |
|---|---|---|
| `open_stream` | a call, `pattern`, `stream` | `{"opened": {call_id}}` once the call was accepted |
| `send_item` | `stream`, `item` | `{"sent": true}` once the item was accepted for sending: it waits for credit first. `err` kind `send` when the call ended or the item is over what the op allows |
| `close_sender` | `stream` | `{"closed": true}`: the half-close |
| `drop_sender` | `stream` | `{"dropped": true}`: the caller gives the sender up without closing it, so that the SDK ends the call as an abandoned sender. A language without deterministic destruction uses the explicit call its SDK has for abandoning a sender, and its port ADR says which; a driver must not wait for a garbage collector |
| `next_item` | `stream` | `{"item": text}`; or `{"ended": {"declared": declared}}`, `{"ended": {"failed": failure}}`; or `{"ended": null}` for a clean end |
| `stream_response` | `stream` | `{"completion": completion}`: the response of a `stream_request`; consumes it |
| `cancel_stream` | `stream`, `reason?` | `{"snapshot": snapshot}`: asks the node to stop the call by its call id, as `cancel` does for a handle; the stream stays, and goes on to read how the call ended. A reason over 256 characters is `err` kind `argument` and nothing is sent; an rpc that fails is `err` kind `rpc` |

## The responder

`serve`, `ready`, `shutdown`, `served`, `release` and `reports` drive a responder, and `warned` reads what the SDK logged about it. The contract a responder serves is
the example contract `acme.orders.v1` (`crates/ostrel-codegen/contracts/acme/orders/v1/orders.proto`), with the ops
`acme.orders.v1.Orders/Create` and the streaming ops `acme.orders.v1.Feed/Watch` (request-stream), `Feed/Sync`
(stream-request) and `Feed/Chat` (channel). A port serves it with the handlers its own code generation makes for that contract, the way a user of the
SDK does, and never by writing the frames by hand. Every `serve` of every scenario names its `group` and `capacity`.

| Command | Arguments | Answers |
|---|---|---|
| `serve` | `as`, `ops`, `group?`, `capacity?`, `drain_timeout_ms?`, `labels?`, `and?` | `{"serving": true}` at once, with the responder starting in the background. `as` names it; `ops` is a list of op names, each served by the handler below; `group` and `capacity` are what its Register carries (the SDK's defaults when absent); `drain_timeout_ms` its drain timeout; `labels` an object of text the first registration declares in its Register; `and` a list of `{ops, group?, capacity?}`, more registrations of the same responder, declared after the first, in order |
| `ready` | `serve` | `{"ready": true}` once every registration was confirmed and its credit granted (the `Grant` frame of the last registration was written); `err` kind `serve` if the responder ends first |
| `shutdown` | `serve` | asks the responder to drain, and answers `{"ended": true}` when it ended, or `err` kind `serve` |
| `served` | `serve` | answers when the responder ended on its own: `{"ended": true}`, or `err` kind `serve` |
| `release` | `gate` | `{"released": true}`: opens the gate of that name. A gate stays open: a handler that reaches it later passes at once |
| `reports` | `count?` (1) | `{"reports": [report]}` once at least `count` reports were made: **all** the reports made since the driver started, in order, never consumed (a later `reports` answers them again, with the new ones after) |
| `warned` | | `{"deprecated": n}`: the number of warnings the SDK has logged since the driver started that say the node serves its release as deprecated, which an SDK logs when a `Welcome` carries `sdk_status` `DEPRECATED` and for no other status. The driver counts the warnings of its SDK's own log (the SDK's logger, whatever the port's runtime calls it) at warning level or above; the answer is read after `ready`, when the `Welcome` has been handled |

### The handlers

Every handler first makes a `started` report. The **request text** is the request payload read as UTF-8, and the text a handler answers with is written as UTF-8 payload. A handler's behaviour is read from the request text:

| Request text | The handler, after its `started` report |
|---|---|
| `gate:<name>` | waits for `release` of `<name>` and answers the text `released:<name>`; if it is stopped first it makes a `cancelled` report and returns the **cancelled error** |
| `cancel` | waits until it is stopped, makes a `cancelled` report and returns the cancelled error |
| `cancelled_now` | returns the cancelled error at once, with no `cancelled` report |
| `app_error:<type>:<payload>` | returns the declared error `<type>`, retryable, with `<payload>` as its payload text (empty when the text has no second `:`) |
| `fail` | ends with the SDK's own *undeclared error*: whatever the port's API calls a handler failure that is not one of the op's declared errors (a returned or rejected error value of a type the op does not declare, not an exception the SDK has to catch). Its description is the text `the secret the handler knew` |
| `panic` | throws an exception the handler does not catch (a panic, an uncaught exception) with the message `the secret the handler knew`. It is the SDK that catches it, and it reports it with its own text, not this one |
| `progress:<percent>:<message>` | reports progress `<percent>` (a non-negative integer, which may be over 100, such as `101`: the SDK itself drops a report over 100; anything that is not an integer is no percent) with `<message>` (empty when absent), then answers the text `progressed` |
| `reporting:<percent>:<gate>` | reports progress `<percent>` with the message `working`, then behaves as `gate:<gate>` |
| anything else | answers with the request text |

The text is split at the first two `:` only; the third part keeps any further `:`.

The **cancelled error** is the SDK's own error for "this handler stopped because it was told to": the runtime
reports it as a cancel acknowledgement when something asked the handler to stop, and as it is when nothing did.

The detail text a node receives for `fail` and `panic` is the runtime's, never the handler's, and a conformant SDK
sends exactly these, which is what `an_error_the_op_does_not_declare_…` reads: `the handler failed with an error the
op does not declare` (`detail_code` `UNDECLARED_ERROR`) for `fail`, and `the handler panicked` (no detail code) for
`panic`.

The streaming ops have handlers of their own:

| Op | The handler |
|---|---|
| `Feed/Watch` | makes the report `{started: {call_id, request}}`; sends each non-empty comma-separated item of its request text as an item; if a send fails it makes a `send_failed` report and returns the cancelled error; then answers an empty response |
| `Feed/Sync` | makes the report `{started: {call_id}}`; reads items until the stream ends; if reading fails it makes an incoming report (below) and returns the cancelled error; at the end it makes `{items: [text]}` and answers the items joined by `,` |
| `Feed/Chat` | makes the report `{started: {call_id}}`; sends the item `hi` (on a failure: a `send_failed` report and the cancelled error); reads until the caller half-closes (on a failure: an incoming report and the cancelled error); answers an empty response |

### Reports

A report is a JSON object with exactly one key naming its kind:

| Report | Shape |
|---|---|
| `started` (a scripted handler) | `{started: {call_id, attempt, key, request, request_type, response_type, declared_errors, tenant, client, user, metadata, forwarded_token, trace}}`: `call_id` text; `attempt` the attempt number as a **string**; `key` text or `null`; `request` the request text; `request_type`, `response_type` text; `declared_errors` an array of text; `tenant` text; `client` an identity; `user` an identity or `null`; `metadata` an object of text; `forwarded_token` text or `null`; `trace` below |
| `started` (a streaming handler) | `{started: {call_id}}`, and for `Feed/Watch` also `request` |
| `cancelled` | `{cancelled: {call_id, why, …}}` with `why` and its extra fields as below |
| `items` | `{items: [text]}` |
| `send_failed` | `{send_failed: text}`: the SDK's description; compared only as present |
| `incoming_stopped` | `{incoming_stopped: {why, …}}`: reading the request stream failed because the handler was stopped; no `call_id` |
| `incoming_failed` | `{incoming_failed: text}`: reading failed for another reason (an undecodable item, a half-close that is not one past the last item); compared only as present |

`trace` is `{trace_id, baggage}`: `trace_id` is the 32 lower-case hex digits of the trace the handler runs in, or `null`
when it is in no valid trace; `baggage` is an object name → text (the decoded values).

`why` is one of: `requested` (with `reason`: the text the node gave), `deadline_passed`, `gone`, `drain_timeout`,
`stream_ended` (with `code`, the upper-snake outcome code the node gave, and `detail_code`), `session_lost`, and `unknown`
for any reason this document does not name (no scenario matches it, so a new reason fails loudly).

A scenario that does not read a report writes `{$any: true}` for it.

## What a port reads of a number it cannot name

Every enum a port decodes from a frame is read the same way by all four ports, whatever the language's enum can
carry; the scenarios that write `{$raw_enum: N}` or the name of a zero value assert it. A port that joins reads this
table and nothing else. Zero is the value a field has when the node left it out. [ADR 1073](../../docs/adr/1073-every-enum-an-sdk-decodes-at-runtime-has-one-reading-of-a-number-it-cannot-name-and-of-zero-decided-from-the-spec-and-asserted-by-a-scenario-on-all-four-ports.md)
gives the reasons, and the ADRs beside it the rest.

| Enum, where it is read | A number the proto does not name, and zero | Decided by |
|---|---|---|
| `OutcomeCode` of a `Final`, of a `Final`'s branch, of a `CallStatus` | the call ends `INTERNAL` with the execution `UNKNOWN`; a branch ends `INTERNAL`/`UNKNOWN` and no other branch or outcome changes; a status is returned with `completion` `INTERNAL`/`UNKNOWN`. Never `OK`, never a code the node chose | [1074](../../docs/adr/1074-an-outcome-code-or-a-call-state-the-sdk-cannot-name-is-a-protocol-violation-of-the-frame-that-carries-it-wherever-the-frame-is-read.md), [1079](../../docs/adr/1079-a-status-whose-outcome-or-branch-the-sdk-cannot-read-is-a-snapshot-of-a-call-that-ended-internal-with-the-execution-unknown-and-a-status-whose-state-it-cannot-read-is-refused.md), [1106](../../docs/adr/1106-an-unreadable-branch-ends-that-branch-internal-and-nothing-else-and-the-branches-of-a-status-which-no-sdk-reads-are-not-a-decoded-position.md) |
| `Executed` of any outcome | `UNSPECIFIED`, never `UNKNOWN`, `NO` or `YES`: the absence of an answer is not the node saying the handler may have run | [1075](../../docs/adr/1075-an-executed-or-a-reject-reason-the-sdk-cannot-name-is-reported-as-unspecified-and-never-as-another-value.md) |
| `RejectReason` of any outcome | `UNSPECIFIED`, on `REJECTED` and on every other code | [1075](../../docs/adr/1075-an-executed-or-a-reject-reason-the-sdk-cannot-name-is-reported-as-unspecified-and-never-as-another-value.md) |
| `CallState` of a `CallStatus` | the `status` command is refused as a protocol violation (`err` kind `rpc`) | [1074](../../docs/adr/1074-an-outcome-code-or-a-call-state-the-sdk-cannot-name-is-a-protocol-violation-of-the-frame-that-carries-it-wherever-the-frame-is-read.md), [1079](../../docs/adr/1079-a-status-whose-outcome-or-branch-the-sdk-cannot-read-is-a-snapshot-of-a-call-that-ended-internal-with-the-execution-unknown-and-a-status-whose-state-it-cannot-read-is-refused.md) |
| `ExchangePattern` of an `Invocation` | that attempt fails with the failure of every unreadable invocation; the handler never runs and the next invocation is served | [1076](../../docs/adr/1076-an-invocation-whose-exchange-pattern-is-unspecified-or-unknown-fails-that-attempt-and-a-heartbeat-ack-attempt-state-the-sdk-cannot-name-ends-the-session.md) |
| `AttemptState.State` of a `HeartbeatAck` attempt | a violation of the session: it ends, whichever position of the list holds the number. That no attempt of the list is acted on is **not** asserted: acting leaves no effect a driver can report once the session is gone, see 1076 | [1076](../../docs/adr/1076-an-invocation-whose-exchange-pattern-is-unspecified-or-unknown-fails-that-attempt-and-a-heartbeat-ack-attempt-state-the-sdk-cannot-name-ends-the-session.md) |
| `SdkStatus` of a `Welcome` | read as supported: the session registers and serves, logs no deprecation warning (`warned` answers 0), and a reading as `DEPRECATED` fails that | [1077](../../docs/adr/1077-an-sdk-status-a-register-refusal-reason-and-a-stream-end-code-the-sdk-cannot-name-never-change-what-the-responder-does.md) |
| `RejectReason` of a `RegisterFailed` | the responder ends with the refusal as for a named reason, reported with `reject_reason` `UNSPECIFIED` and no other | [1077](../../docs/adr/1077-an-sdk-status-a-register-refusal-reason-and-a-stream-end-code-the-sdk-cannot-name-never-change-what-the-responder-does.md) |
| `OutcomeCode` of a `StreamEnd` | the handler is stopped and told `STREAM_INTERRUPTED` | [1077](../../docs/adr/1077-an-sdk-status-a-register-refusal-reason-and-a-stream-end-code-the-sdk-cannot-name-never-change-what-the-responder-does.md) |

No port is entitled to another reading ([1078](../../docs/adr/1078-the-four-ports-differ-in-how-they-spell-an-enum-and-in-nothing-they-do-on-reading-one.md)): they differ in the spelling of their own
`UNSPECIFIED` and nowhere else. The contract options of `options.proto` are read by the code generator and the node, not
by an SDK at runtime, and the branches of a `CallStatus` are read by no SDK, so neither has a scenario.

## Frames that are not commands

A frame a scenario writes (a `send` step, the `message` of a `reply`, the client frames of a `raw_invoke`) may write
`{$raw_enum: N}` and `{$unset: true}` as the value of a field of a frame. They belong to the runner and not to a
driver, so no command lists them. A bare number on an enum field is not accepted, so `$raw_enum` is the one way to
write a number the proto does not name; `$unset` is the field left out, where the field has presence.
`README.md`, "Frames and patterns", gives them, what each changes on the wire and what is refused at load.
