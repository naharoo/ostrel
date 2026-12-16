# 0569. A claimed invocation says whether its call encrypts, and a payload that cannot be opened ends its call

- Status: Accepted; amended by [0571](0571-a-claimed-invocation-whose-key-the-provider-could-not-give-is-opened-again-within-the-calls-time.md)
- Date: 2026-12-16

## Context

A claimed invocation is delivered to a Responder with the request, the forward blob and the forwarded token a call
was admitted with, which are envelopes where the call's policy encrypts payloads (the token whenever a key
provider is configured). The delivery must know whether they are envelopes without guessing from their bytes, and
must decide what a call is when it cannot open one. The call record also keeps the user attributes a call's spans
show, a message field whose type may not change.

## Decision

- `Invocation` carries `encrypt_payloads`, which each adapter fills from the policy snapshot of the call's record,
  so delivery learns it in the claim and reads nothing a second time.
- Delivery opens in the core (`open_claimed`), before the edge frames the invocation. A payload it cannot open
  ends the call through `resolve` as a failure `INTERNAL`, never delivering the invocation: with detail code
  `KEY_UNAVAILABLE` where the key cannot be had, and with `PAYLOAD_CORRUPT` where the bytes are no envelope for
  the call, op and purpose (bytes in the clear, or an envelope sealed for another call or purpose). The second
  code is new because the spec names a detail code only for the key; an operator must not be told a key is
  missing when a payload was swapped, and a corrupt payload is never read as plaintext.
- The user attributes are kept in a new field, `sealed_trace_user_attributes` (the envelope of the encoded
  attributes), and the old field is left empty then; field numbers and types are never changed. A node that does
  not know the new field shows no attributes, never the sealed bytes.
- The spans open the attributes where they are described, through a seal the composition root sets after it has
  built it, because the Backend the seal is built over is the one the spans describe through. Attributes that
  cannot be opened, or are read before the seal is set, are left off a span; a span never fails a call.
- An admission is sealed once, all or none, before the first try; a retry of the admission sends the same call,
  because every seal uses a fresh nonce and a rebuilt call would not be the same call to the Backend. A key the
  provider could not give is asked again after the backoff floor while the wait leaves the admission try floor of
  the call's time; a refusal is not.

## Consequences

A node with a provider whose Backend holds a call it cannot open fails that call at its first delivery, visibly,
instead of handing a Responder bytes it cannot read. A transient provider failure at delivery also ends the call
now; asking again within the deadline is left for the result side of this stage.
