# 0234. The CallHeader payload is item 1 of `up` and counts against its grant, and a streaming op needs a window

- Status: Accepted. Amended by [0635](0635-a-streaming-op-whose-window-of-bytes-is-below-its-largest-item-is-refused.md)
- Date: 2026-12-12

## Context

[§16.2](../spec/16-streaming.md) says the initial `CallHeader` payload, if any, is item seq 1 for stream-request patterns, with an `[SD]` that the first frame may carry no payload. It does not say whether that item is paid for out of the initial grant of `up` like every item after it, and a window of zero items, which [§10](../spec/10-op-policy.md) lets a policy say, would make the first item unsendable without any rule noticing. M3 decision 7 settles the first; the second is a rule of [§9.6](../spec/09-registry.md) that does not exist.

## Decision

**The `CallHeader` payload of a `STREAM_REQUEST` or `CHANNEL` call is item 1 of `up` and counts against the initial grant of `up`, in items and in bytes**: it is one of the `window_items` items and its length is part of the `window_bytes` bytes, as any item is. A `REQUEST_STREAM` has no `up` channel, so its `CallHeader` payload is the request and costs no credit. The `[SD]` of [§16.2](../spec/16-streaming.md) stays as it is, so a header without a payload leaves item 1 to the first `Item` frame, which is then seq 1 and costs the same.

**A streaming op whose effective `stream.window_items` is 0 is invalid.** A new semantic rule, `STREAM_WINDOW_ITEMS` (an error, after `STREAM_ALO` in the rule table), judges the value the op resolves to and points at the layer that set it, as the other value rules do ([ADR 0060](0060-semantic-rules.md)). It applies to the three streaming exchange patterns, since `down` is paid for from the window too. It needs no new outcome: an op that breaks an error rule is marked `INVALID` ([§7.3](../spec/07-configuration.md)), a call to it ends `REJECTED/POLICY_INVALID` and a registration of it is refused `RegisterFailed{POLICY_INVALID}`, both of which exist and are tested. A request-response op with `window_items: 0` is not judged: its stream options are ignored.

**`stream.window_bytes` is not checked by this rule.** A window of bytes smaller than the items a stream carries is an unsendable item, not a stream that can never start, and what it means depends on the per-item limits M3e builds; it is recorded in `DEFERRED.md` for that package.

## Consequences

- An op that sets `window_items: 0` today fails the push that carries it, and an op already registered becomes `INVALID` on a reload.
- M3e budgets item 1 against `up` from the first `Item` of its `append`, with no special case for the header.
- The rule code `STREAM_WINDOW_ITEMS` is immutable like every code of the table.

## Alternatives considered

**Item 1 outside the grant.** Rejected: a stream whose first item is free is a stream whose window is one larger than its policy says, and `max_item_bytes` would then be bounded by nothing for that item.

**Refusing a zero window at admission, not as a rule.** Rejected: the op would register and fail on every call. A rule fails the push that makes the mistake.
