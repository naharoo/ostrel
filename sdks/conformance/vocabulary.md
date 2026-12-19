# The commands of the driver

Every command is a JSON line `{"id", "cmd", …arguments}` and is answered with `{"id", "ok": <result>}` or
`{"id", "err": {"kind", "message"}}`. The time commands (`advance`, `asleep`, `waits`, `jitter`) are in
`PROTOCOL.md`. Text arguments and results are UTF-8; a port that cannot hold a payload as text does not belong
to this vocabulary.

## Shapes a result is made of

| Name | Shape |
|---|---|
| completion | `{"response": text}`, `{"declared": {type, payload, retryable, message, executed}}` or `{"failed": failure}` |
| failure | `{code, executed, reject_reason, detail, detail_code, attempts, retry_after_ms}`; `code`, `executed` and `reject_reason` are the upper-snake names of the proto enums |
| snapshot | `{call_id, op, state, cancel_requested, completion?}` |
| branch | `{group, completion}` |

## Connecting

| Command | Arguments | Answers |
|---|---|---|
| `connect` | `assertion?` and `client_id?` | `{"connected": true}`. Without `assertion` the client is configured from the environment (`OSTREL_*`); with it the assertion is projected into a file and the client authenticates by federation. The client is built on the manual clock, with a reconnect back-off drawn by `jitter`. |

## Any command

`trace` (optional, on any command): `{traceparent, baggage?}`. The command runs inside the remote span and
baggage it names, as an application that is itself traced would call the SDK.

## The caller

A call is built from: `op`, `payload?` (text), `opening?` (true: no request payload, for a streaming op),
`first_item?`, `timeout_ms?`, `key?`, `dedup?` (`header`, `generated` or `request`), `user_token?`,
`target_group?`, `metadata?` (object of text), `request_type?`.

| Command | Arguments | Answers |
|---|---|---|
| `call` | a call | `{"completion": completion}` after the call ends |
| `start` | a call, `handle` | `{"started": {call_id, attached, deprecated}}` and keeps the handle, or `{"ended": completion}` |
| `attach` | `call_id`, `handle`, `timeout_ms?`, `expecting?` (an op) | as `start` |
| `result` | `handle`, `progress?` (true) | `{"completion", "progress"?: [{percent, message}]}`; consumes the handle |
| `cancel` | `handle`, `reason?` | `{"snapshot": snapshot}`; the handle stays |
| `detach` | `handle` | `{"detached": true}`; consumes the handle |
| `cancel_call` | `call_id`, `reason?` | `{"snapshot": snapshot}` |
| `cancel_by_key` | `op`, `key`, `reason?` | `{"snapshot": snapshot}` |
| `status` | `call_id`, `with_result?` (true) | `{"snapshot": snapshot}` |

An argument the SDK refuses answers `err` with kind `argument`; a call that fails to start answers `err` with a
failure; a cancel or status that fails answers `err` with kind `cancel` or `rpc`.

## Broadcast

| Command | Arguments | Answers |
|---|---|---|
| `start_broadcast` | a call, `handle` | `{"started": {call_id}}` |
| `attach_broadcast` | `call_id`, `handle` | `{"started": {call_id}}`, `call_id` null when the Broadcast had ended |
| `next_branch` | `handle` | `{"branch": branch}`, or `{"branch": null}` once there are no more |
| `collect_broadcast` | `handle` | `{"collected": {outcome: completion, branches: [branch]}}`; consumes the handle |

## Streaming calls

`pattern` is `request_stream`, `stream_request` or `channel`; `stream` names the stream in later commands.

| Command | Arguments | Answers |
|---|---|---|
| `open_stream` | a call, `pattern`, `stream` | `{"opened": {call_id}}` |
| `send_item` | `stream`, `item` | `{"sent": true}`, after the item was accepted for sending (waits for credit) |
| `close_sender` | `stream` | `{"closed": true}`, the half-close |
| `drop_sender` | `stream` | `{"dropped": true}`, the sender is dropped without closing |
| `next_item` | `stream` | `{"item": text}`, `{"ended": {declared…}}`, `{"ended": {failed…}}` or `{"ended": null}` for a clean end |
| `stream_response` | `stream` | `{"completion": completion}`, the response of a stream-request |

## The responder

The driver serves the ops it is given with scripted handlers. A handler reads its request text:

| Request text | The handler |
|---|---|
| `gate:<name>` | waits for `release` of `<name>` or for its cancellation, then answers `released:<name>` |
| `cancel` | waits for its cancellation and returns the cancelled error |
| `cancelled_now` | returns the cancelled error at once |
| `app_error:<type>:<payload>` | answers with a declared error of that type, retryable |
| `fail` | returns an undeclared error that carries a secret text |
| `panic` | panics |
| `progress:<percent>:<message>` | reports progress then echoes |
| `reporting:<percent>:<gate>` | reports progress and waits as `gate:<gate>` does |
| anything else | answers with the request text |

`acme.orders.v1.Feed/Watch` (request-stream) sends each comma-separated item of its request; `Feed/Sync`
(stream-request) answers with the items it read, joined by commas; `Feed/Chat` (channel) sends `hi` and reads
until the caller half-closes.

| Command | Arguments | Answers |
|---|---|---|
| `serve` | `as`, `ops`, `group?`, `capacity?`, `drain_timeout_ms?`, `labels?`, `and?` (a list of `{ops, group?, capacity?}`, more registrations of the same responder) | `{"serving": true}` at once |
| `ready` | `serve` | `{"ready": true}` once every registration was confirmed and credit granted |
| `shutdown` | `serve` | asks the responder to drain and answers `{"ended": true}` when it ended, or `err` with kind `serve` |
| `served` | `serve` | answers when the responder ended on its own: `{"ended": true}`, or `err` with kind `serve` |
| `release` | `gate` | `{"released": true}` |
| `reports` | `count?` (1) | `{"reports": [report]}` once `count` reports were made, in order |

A report is `started` (call id, attempt, key, request, types, declared errors, tenant, identities with typed
attributes, forwarded token, metadata, trace), `cancelled` (call id, `why`, `reason?`), `items`, `send_failed`,
`incoming_stopped` or `incoming_failed`. `$any: true` stands for a report a scenario does not read.
