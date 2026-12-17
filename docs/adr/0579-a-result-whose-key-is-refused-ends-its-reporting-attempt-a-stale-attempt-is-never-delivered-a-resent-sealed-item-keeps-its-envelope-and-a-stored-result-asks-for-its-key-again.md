# 0579. A result whose key is refused ends its reporting attempt, a stale attempt is never delivered, a resent sealed item keeps its envelope, and a stored result asks for its key again

- Status: Accepted. Amends [0570](0570-the-result-a-call-keeps-is-sealed-where-it-is-written-and-opened-where-a-party-is-answered-with-it.md)
- Date: 2026-12-17

## Context

The review of the core of payload encryption found five places where a key the provider cannot give, or refuses, leaves the node doing less than the spec says. A result whose key the provider refuses ended its call through a resolve aimed at the call, which a call with a live attempt does not complete on, so the call waited for the lease of the attempt that had just reported, and its outcome did not say the handler ran. An invocation whose opening waited for a key was delivered whatever became of its attempt meanwhile. A stream item sent again was no longer a duplicate, because sealing draws a fresh nonce and the Backend knows a duplicate by its bytes. A stored result was opened once, so one throttled `Decrypt` made an intact result unreadable. A fake Backend that completed such calls at once had hidden the first of these, as it had hidden the end of an unopenable invocation.

## Decision

- **A result whose key the provider refuses ends the reporting attempt.** The resolve names the attempt that reported, so the attempt and its call end at once, as the end of an unopenable invocation does. The outcome says `executed: YES`: this Responder ran the handler, and the spec says `executed: NO` only of the admission that cannot make its DEK. The first item of a streaming call that cannot be opened ends its claimed attempt the same way; the reads of later items still name the call, whose attempt is running and is told to stop. The fake Backend of the tests now keeps a call with a live attempt open on a failure that names the call, and ends attempt and call on one that names the attempt, as the memory Backend does.
- **A stale attempt is never delivered.** After an opening that waited for a key, and after the opening of a sealed first item, the node reads the call and delivers the attempt only if the Backend still lets it run: not ended, and its lease not run out at the Backend's own time (the instant of the lease counts as run out). Otherwise nothing is sent and nothing is ended; the Backend decides what becomes of the call, and the Session gives the credit back. A Backend that cannot answer counts as not live: the attempt ends with its lease and the call goes on. A delivery that did not wait reads nothing more. The re-check was chosen over renewing the lease before the opening starts: a renewal is a write on every delivery and would keep alive an attempt the node may never deliver. The Session still reads no frame and no heartbeat while it waits; that is the delivery package of stage 7c and has a row in `docs/DEFERRED.md`.
- **A resent sealed item is appended as the bytes it was first sealed as.** The writer of a channel remembers the item of the highest seq it sealed (seq, plaintext, envelope) and appends the same envelope for a resend of that seq and plaintext, so the Backend answers `Duplicate` again. A resend of a lower seq leaves the memory alone, an item of the same seq with another plaintext replaces it, and nothing is remembered where nothing is sealed. The clones of a writer share the memory, and the Session keeps one writer for the items of an attempt. A resend through another writer, as of another node, is not covered: nothing carries the memory there.
- **A stored result asks for its key again.** Opening the response, the declared error or the branch of a finished call for a party asks again, through the helper that every other open path uses, until the call's deadline leaves under the try floor; a refusal is asked once. A party that reads after the call's deadline gets one try, and the result stays intact for the next read. The inspection reads once: its reader is an operator who reads again.
- **The first item of a caller is logged by the judge.** An op that logs payloads has the judge of the caller's items write the first item it takes, when the header omitted it.

## Consequences

- A refused result key ends the call at the report, not at the attempt's lease, and a stalled provider cannot cause an attempt to run twice by delivery after a long wait.
- A resend of a stream item within one conversation or Session is idempotent again; a node that dies between the append and its acknowledgement leaves the resend to the other node, which seals afresh and is refused as out of order. The streaming call cannot be attached to by another node, so this costs no delivery.
- The writer keeps one item's plaintext and envelope in memory per channel while the stream lasts, only where the op encrypts.
- A result read after the call's deadline during a key outage is told `KEY_UNAVAILABLE` at once and is readable after the outage.
- Reading the call before delivery costs one Backend read, and only after a wait or for a sealed first item.

## Alternatives considered

- Renewing the attempt's lease before opening: a write on every delivery, and it keeps an attempt alive that may not be delivered.
- Deriving the nonce from the plaintext so a reseal is byte-identical: a synthetic IV is another construction than the AES-GCM the envelope specifies.
- Having the Backend compare sealed items by their charged size or seq alone: it would call two different items a duplicate.
- Bounding the opening of a stored result by the party's attach timeout: the call's own deadline is the bound every other open path uses.
