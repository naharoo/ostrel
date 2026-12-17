# 0631. A client with fewer bytes than its largest item is read at each poll

- Status: Accepted. Amends [0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md)
- Date: 2026-12-17

## Context

A node read the grant of the channel a client writes at each poll only once the client had used every item or every byte it was told. A client with an item left and too few bytes for the item it waited to send was not polled, so credit that arrived while its notification was lost waited for the next notification.

## Decision

The forwarder of a grant knows the op's `max_item_bytes` and counts a client as blocked while the bytes it has left are fewer than that, so its poll reads the grant. The node never learns the size of the item the client waits to send, which is why the bound is the largest item. Both sides take it: the caller's from the judge of its items, the Responder's from the invocation's stream limits. The end-to-end scenario through two nodes with the notifications dropped (`stream_credit_polls`) asserts the poll serves such a caller.

## Consequences

A client with plenty of bytes left is not polled more often than before; one near its limit is read each 200 ms.
