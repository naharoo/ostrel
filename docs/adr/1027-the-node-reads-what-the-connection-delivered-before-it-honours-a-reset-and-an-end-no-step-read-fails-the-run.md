# 1027. The node reads what the connection delivered before it honours a reset, and an end no step read fails the run

- Status: Accepted. Amends [0922](0922-what-a-client-ends-on-a-stream-the-node-finished-is-teardown-and-a-scenario-proves-only-what-a-refusing-node-lets-it-observe.md)
- Date: 2026-12-20

## Context

Two promises of the harness were not kept by its code.

The README says a client that half-closed and then reset fails a step asking for a bare reset "in every run and
whichever order the two frames arrived in". The reader of an exchange watches two things, the reset and the
data, and it watched the reset first: when the node read the frame that ended the client's half and the reset
in one read, the reset arm answered, the half-close was never recorded and the frame the client ended on was
dropped. A client that half-closed and then reset passed. The ordering was the kernel's: the same client fails
when the two frames arrive in separate reads.

The README and ADR 0922 both say a half-close or a reset on an accepted stream nobody read fails the scenario.
Only frames were checked. An end lives beside the inbox, and the end of a run never looked at it, so a client
that ended a stream where the protocol forbids it passed unless a step happened to read that stream.

## Decision

- **A reset is honoured only after what the connection had already delivered is read.** The reader drains the
  buffered frames and the end of the client's half before it records the reset, so the end says the half-close
  came first and the last frame the client wrote is still the scenario's to read.
- **An end the client wrote that no step read fails the run after its last step**, on a stream the node has not
  finished, which is the rule ADR 0922 states; an end on a stream the node finished is teardown and nobody's to
  read. Reading an end records which end was read, so a client that half-closes and then resets still owes the
  reset to a step.
- **An end is recorded before the frame it arrived with can be read.** A step that read that frame therefore
  has the end behind it, so whether an end is unread when a run ends is a fact of the stream and not of how the
  node's tasks were scheduled.

## Consequences

A scenario can pin that a client did not end a stream it had to keep open, which it could not before. The
ordering is proven rather than argued: the test puts a proxy between the client and the node that holds the
frame ending the client's half until the reset and writes both in one write, so the node reads them together
whatever the machine does. The 125 shipped scenarios pass unchanged against the Rust SDK, so no scenario was
passing because a frame written before a reset was dropped.

## Alternatives considered

- **Keeping the reset arm first and weakening the README.** The promise is the one a port needs: whether a
  client's end is read as one end or two must not depend on segmentation.
- **Ignoring every unread end.** It would leave the written rule unenforced and hide a half-close written where
  the protocol forbids one.
