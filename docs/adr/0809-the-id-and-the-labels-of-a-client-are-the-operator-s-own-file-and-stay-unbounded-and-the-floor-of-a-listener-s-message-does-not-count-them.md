# 0809. The id and the labels of a Client are the operator's own file and stay unbounded, and the floor of a listener's message does not count them

- Status: Accepted
- Date: 2026-12-19

## Context

[ADR 0716](0716-the-fields-a-frame-carries-beside-a-payload-have-bounds-and-the-floor-of-a-listener-s-message-counts-them.md) bounded every field a caller sets and made the floor of `max_message_bytes` count them. What it left out are the identity of a Client (its id and labels, set by the registry file the operator writes), the ids a node generates, timestamps and the stream limits: none is a size a caller sets, so a payload at a cap is carried unless an operator's own file makes those fields extreme.

## Decision

- A Client's id and labels are not bounded by config validation and the floor does not count them. The operator who wrote the file chose their size, and a listener whose `max_message_bytes` was set from the floor refuses a payload at a cap only when the operator gave a Client labels of kilobytes. The refusal is the transport's, by size, and is not silent.
- A bound would need numbers (a count of labels, a length of a key and a value) that nothing in the spec gives, and a refusal at config load of a registry that works today. It is not built; a deployment that depends on payloads at a cap with large labels sets `max_message_bytes` above the floor.
- The row is deleted.

## Consequences

The floor stays what ADR 0716 made it. The one case where a payload at a cap is refused by the transport needs an operator to write labels of kilobytes.
