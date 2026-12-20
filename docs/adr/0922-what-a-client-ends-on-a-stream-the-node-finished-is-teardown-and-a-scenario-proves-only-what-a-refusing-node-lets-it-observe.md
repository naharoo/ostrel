# 0922. What a client ends on a stream the node finished is teardown, and a scenario proves only what a refusing node lets it observe

- Status: Accepted. Amended by [1027](1027-the-node-reads-what-the-connection-delivered-before-it-honours-a-reset-and-an-end-no-step-read-fails-the-run.md): what makes the rule observable, and the reset that arrives with the end
- Date: 2026-12-19

## Context

A unary call's half-close is written by the client right after its header, so it can arrive before or after the
node finishes the stream. Arriving after, the harness ignored it; arriving before, it was reported as a frame no
step read, and a scenario passed on most runs and failed under load. Separately, a node that refuses a connection
accepts the TCP connection and drops it, so the number of times a client sent before it gave up cannot be observed;
a scenario that claimed it flaked 6 runs in 10.

## Decision

- **Once the node has finished or reset a stream, the half-close or reset the client wrote is teardown** whichever
  came first, and is not "what no step read". Before that moment an unread end is still a failure.
- **A scenario claims only what the node can observe.** The resend after a request proved never written is pinned by
  the REFUSED_STREAM scenario, where the node sees each stream; the refused-connection scenario pins the outcome
  (UNAVAILABLE, nothing read) and bounds the sendings to one or two (`counted: {refused: {$one_of: [1, 2]}}`), because
  whether the first sending counts as never written is the client's own call and an exact count is racy.
- **`$lacks` is a pattern operator**: the value is a string that does not hold the text. It exists so a scenario can
  prove that nothing a handler knew reaches a frame.

## Consequences

- No scenario depends on whether a client ends a stream a moment before or after the node's last frame.
- The rule is observable because the node records an end before the frame it arrived with can be read: a step
  that read that frame has the end behind it, so an end left unread when a run ends is a fact of the stream
  and not of how the node's tasks were scheduled.
- A client that half-closes or resets where it must not is caught only when a step reads that stream before the node
  finishes it, or when the node has not finished it by the end of the scenario. After `finish`, `reset` or a `final`
  frame, an end the client wrote is teardown whichever came first, and no scenario can tell a late one from an early one.

## Alternatives considered

- **Add an `expect` for the half-close to every unary scenario.** It pins an order the protocol does not give.
- **Ignore every unread half-close.** It would hide a half-close written where the protocol forbids it.
