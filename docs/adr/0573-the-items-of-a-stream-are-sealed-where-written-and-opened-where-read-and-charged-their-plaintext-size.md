# 0573. The items of a stream are sealed where written and opened where read, and charged their plaintext size

- Status: Accepted
- Date: 2026-12-16

## Context

A stream item is stored user data. Its envelope is longer than the plaintext, while the credits and windows a caller
and a Responder reason about are counted on the plaintext they send and receive. The Backend counted the bytes of the
payload it was handed, so sealing would have made a caller that spends its grant exactly end `NoCredit`, and a first
item exactly at the window end `BackendContradicted`: turning encryption on would fail a call that succeeds with it off.

## Decision

- An item is sealed under purpose `item_up` or `item_down` with its seq in the associated data, in the channel writer
  that appends it, and the first item a header carries is `item_up` seq 1, sealed before the call is admitted so that
  a key that cannot be had refuses the call and writes nothing.
- It is opened by the channel reader that forwards it, and by the step that tells a Responder of the call for the
  first item. An item that is no envelope for its place ends the call `INTERNAL` with `PAYLOAD_CORRUPT`; a key the
  provider could not give is asked for again within the call's time and ends it with `KEY_UNAVAILABLE`. The reader
  stays at the item it could not open.
- An item carries the bytes it is charged, which are the plaintext size the caller and the Responder see. A Backend
  adds those bytes to the channel's total and refuses an item that takes the total past the bytes granted, and
  returns them with the item. Sealing changes no admission, credit or window arithmetic; the envelope's overhead is
  borne by storage alone. This amends what a Backend counts: the length of the payload it is handed is no longer the
  charge.
- The place of an item is the call, op, tenant, the op's encrypt flag and the call's deadline. A caller's stream takes
  it from the admission, a Responder's from the claimed invocation; a parked frame of a Session keeps its own, because
  the stream of an attempt is forgotten when its result is read while frames behind it are still to be written.
- The stream item row of the enumeration of protected fields is `Sealed` through its own scenario, and no field is
  left in the clear.

## Consequences

The Backend and its adapters no longer see an item's plaintext. Every item is one more envelope to open for the
node that forwards it. The tenant is not part of the associated data of an envelope, only of the key an item is
sealed under.

## Alternatives considered

Charging the sealed size, and growing the grants by the envelope overhead: both make a window mean something other
than what the caller and the Responder were told.
