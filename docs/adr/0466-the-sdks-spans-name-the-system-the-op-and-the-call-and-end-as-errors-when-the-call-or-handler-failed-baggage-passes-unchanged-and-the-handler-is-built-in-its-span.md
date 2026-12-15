# 0466. The SDK's spans name the system, the op and the call and end as errors when the call or handler failed, baggage passes unchanged, and the handler is built in its span

- Status: Accepted. Amends [0454](0454-the-sdk-sends-the-current-context-under-an-ostrel-call-span-and-runs-a-handler-under-an-ostrel-handle-span.md)
- Date: 2026-12-15

## Context

ADR 0454 gave the SDK spans no status and no attributes, re-encoded baggage (dropping the properties of its members and
percent-encoding keys, which other W3C implementations do not decode), read an `Invocation.trace` as long as it split
into four fields, and entered the handler's context only when its future was polled.

## Decision

- Both spans carry `rpc.system` = `ostrel` and `ostrel.op`; `ostrel.call_id` once the node accepted the call (`ostrel.call`)
  or from the start (`ostrel.handle`).
- `ostrel.call` ends as an error, with the code and never the node's detail, when the call failed, was refused, or the op
  answered with a declared error; `ostrel.handle` ends as an error when the handler answered a declared or an
  undeclared error, was cancelled, panicked or was dropped before it finished.
- A baggage member keeps its properties. A key is sent as it is; a value is percent-encoded; a member whose key is not a
  token or whose value does not decode is not received. A handler that did not change the baggage it received sends
  the text it received as it came.
- `Invocation.trace` is a traceparent only when it has the version `00`, four fields, lower-case hex of 32, 16 and 2
  digits, and neither id all zero; anything else starts the handler span as a root and is said at `DEBUG` with the call
  id and not the text.
- The handler's future is built with its span's context current. Work the handler spawns on another task does not
  inherit the context, which the crate's documentation says.

## Consequences

A failed call and a failed handler no longer look like successes in a trace. A Responder that reads `Invocation.trace`
itself sees what it saw before for every traceparent the node writes.
