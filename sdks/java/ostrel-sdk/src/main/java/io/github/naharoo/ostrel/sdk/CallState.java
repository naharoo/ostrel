package io.github.naharoo.ostrel.sdk;

import java.util.Optional;

/** Where a call stands. */
public enum CallState {
  /** The call was admitted. */
  ADMITTED,
  /** The call waits for a responder. */
  WAITING,
  /** The call is queued. */
  QUEUED,
  /** A responder runs the call. */
  RUNNING,
  /** The call waits between two attempts. */
  BACKOFF,
  /** The call ended. */
  COMPLETED;

  static Optional<CallState> fromWire(int number) {
    CallState[] all = values();
    return number >= 1 && number <= all.length ? Optional.of(all[number - 1]) : Optional.empty();
  }
}
