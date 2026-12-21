package io.github.naharoo.ostrel.sdk;

/** What one frame of a streaming call's stream told its caller. */
sealed interface StreamRead {
  /** The call Ostrel accepted. */
  record Accepted(AcceptedCall call) implements StreamRead {}

  /** One item the responder sent. */
  record Item(io.github.naharoo.ostrel.sdk.wire.Item item) implements StreamRead {}

  /** What the node added to the grant of the channel up. */
  record Credits(io.github.naharoo.ostrel.sdk.wire.Credits credits) implements StreamRead {}

  /** How the call ended: the last frame of the stream. */
  record Final(Completion completion) implements StreamRead {}

  /** The stream carries nothing more, and no outcome of the call came on it. */
  record Broken(StreamBroken broken) implements StreamRead {}

  /** The frames of the stream do not form a call a caller can follow. */
  record Violated(ProtocolViolation violation) implements StreamRead {}
}
