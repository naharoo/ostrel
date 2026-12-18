# 0574. The first item of each direction of a stream is logged from its plaintext where the node judges it

- Status: Accepted. Amends [0475](0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md) and [0484](0484-the-first-item-of-a-stream-is-no-request-payload-and-admission-writes-no-line-for-it.md)
- Date: 2026-12-16

## Context

[0475](0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md) and
[0484](0484-the-first-item-of-a-stream-is-no-request-payload-and-admission-writes-no-line-for-it.md) left the items of a
stream out of `log_payloads` while stream items were stored as the caller and the Responder sent them. Items are now
sealed before the Backend holds them ([0573](0573-the-items-of-a-stream-are-sealed-where-written-and-opened-where-read-and-charged-their-plaintext-size.md)),
and the log of a payload must never come from opening what the Backend holds for the sake of a log.

## Decision

- An op whose effective policy sets `log_payloads` has the first item of each direction of a stream written, at DEBUG, as
  JSON cut to 4 KiB, in the context of its call, under the lines "the first item of the request stream of a call" and
  "the first item of the response stream of a call". Later items are not logged.
- The caller's first item is the payload of the header of a `StreamRequest` or `Channel` call. Admission writes it from
  the plaintext it holds before sealing, where it wrote no line before; a `RequestStream` call's payload is still its
  request and still has the request line.
- The Responder's first item is written by the judge of the Responder's items, from the message it decoded to judge the
  item, which is plaintext before it is sealed. The judge takes the context of the attempt from the invocation it is
  built for and writes only when its call's policy sets `log_payloads`; an item the judge refuses is not logged.
- The judge is built for each invocation of a streaming call, so an attempt that is delivered again writes its first
  item again, under the context of that attempt.

## Consequences

- No line is ever written from an envelope or a decryption done for a log.
- The items after the first stay out of the log; logging them would write a line per item and is a decision for the
  maintainer.
- The guide states which items are logged.
