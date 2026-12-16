# 0485. A payload above 64 KiB on the wire is not decoded for a line, and rendering stops at the cut

- Status: Accepted. Amends [0475](0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md)
- Date: 2026-12-15

## Context

A payload line decoded the whole message, serialised it in full with every default field written, and only then cut
it to 4 KiB. A repeated field of empty sub-messages costs 2 bytes per element on the wire and hundreds of bytes of JSON
each, so a request of a few MiB could allocate hundreds of MiB to write 4 KiB, and its bytes were decoded a second time
after admission had decoded them. Both the request and the Responder's response are inputs of another party.

## Decision

- A payload larger than 64 KiB on the wire (`MAX_RENDERED_WIRE_BYTES`) is not decoded: the line says
  `[a payload of N bytes, too large to show]`. The line's `bytes` field still carries the size.
- Below the bound the message is serialised into a writer that keeps the first 4 KiB and refuses the write that goes
  past them, which stops the serialisation: its cost is bounded by the cut, not by the output.
- A cut text ends on a character boundary and the mark says how large the payload was on the wire:
  `… [cut: N bytes of protobuf]`. This replaces "how long the whole was" in the spec's `[SD]` sentence, since the whole
  JSON is no longer built.
- Admission renders the message it already decoded, so the request is decoded once.

## Consequences

- A payload of 64 KiB or less is shown (cut at 4 KiB); one byte more is shown as its size.
- The HTTP edge's response transcoding keeps its own, unrelated, output; only log lines are bounded.
