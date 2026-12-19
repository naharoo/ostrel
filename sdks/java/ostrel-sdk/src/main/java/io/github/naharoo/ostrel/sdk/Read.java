package io.github.naharoo.ostrel.sdk;

/** What one frame of a call stream told a request-response caller. */
sealed interface Read {
  /** The call Ostrel accepted. */
  record Accepted(AcceptedCall call) implements Read {}

  /** The latest report of the call's responder. */
  record Progress(ProgressReport report) implements Read {}

  /** How the call ended. */
  record Completed(Completion completion) implements Read {}

  /** The stream carries nothing more, and no outcome of the call came on it. */
  record Broken(StreamBroken broken) implements Read {}

  /** The frames of the stream do not form a call a caller can follow. */
  record Violated(ProtocolViolation violation) implements Read {}
}
