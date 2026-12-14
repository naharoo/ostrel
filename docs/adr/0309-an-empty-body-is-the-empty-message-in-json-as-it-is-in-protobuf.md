# 0309. An empty body is the empty message in JSON as it is in protobuf

- Status: Accepted
- Date: 2026-12-13

## Context

The HTTP edge serves one op in two content types and is required to treat a call alike in both. An empty protobuf body is the empty message, and the admission hashes it as one. An empty JSON body was refused as a body that is not the JSON of the message. The same call, with no body, was therefore admitted when sent as protobuf and refused when sent as JSON, and a caller that retried it in the other form with an idempotency key would never have attached to the first. The spec is silent.

## Decision

1. **An empty body is the empty message in both forms.** `json_to_protobuf` reads an empty body as `{}`, whatever the op's policy for unknown keys. The two forms of a call with no body are the same protobuf, so they hash alike and claim one idempotency key.
2. A body of nothing but whitespace is not empty: it is not the JSON of a message and is refused as such.
3. An op whose request message has no required fields is callable with no body over either content type. Where the message does require fields, the validation of the message refuses the empty message and names the field, which is a better refusal than a parse error.

## Consequences

The edge needs no rule of its own: the one place that reads JSON for both edges decides it. A gRPC caller is unaffected, since it never sends JSON.

## Alternatives considered

- **An empty body is refused in both forms.** It would make an op with no required fields uncallable without sending `{}` in protobuf, which is the empty message in the wire form callers use to say nothing. Rejected.
