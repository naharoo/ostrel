package io.github.naharoo.ostrel.sdk;

import java.util.Optional;

/** How a call ended, as the gateway names it. */
public enum OutcomeCode {
  /** The op answered. */
  OK,
  /** The op answered an error it declares. */
  APP_ERROR,
  /** The call was refused before it ran. */
  REJECTED,
  /** A quota refused the call. */
  THROTTLED,
  /** The node had no room for the call. */
  OVERLOADED,
  /** No responder serves the op. */
  NO_RESPONDERS,
  /** No node could take the call. */
  UNAVAILABLE,
  /** The responder was lost while it ran the call. */
  RESPONDER_LOST,
  /** The responder failed while it ran the call. */
  RESPONDER_FAILED,
  /** The call's deadline passed. */
  DEADLINE_EXCEEDED,
  /** The call was cancelled. */
  CANCELLED,
  /** The stream of a streaming call broke. */
  STREAM_INTERRUPTED,
  /** A streaming call ended before all its items were sent. */
  INCOMPLETE,
  /** The idempotency key is held by another call. */
  IDEMPOTENCY_CONFLICT,
  /** The result of the call is no longer kept. */
  RESULT_EXPIRED,
  /** The gateway failed. */
  INTERNAL;

  /** The code a wire number stands for; nothing for the unspecified and every unknown number. */
  static Optional<OutcomeCode> fromWire(int number) {
    io.github.naharoo.ostrel.sdk.wire.OutcomeCode wire =
        io.github.naharoo.ostrel.sdk.wire.OutcomeCode.forNumber(number);
    if (wire == null
        || wire == io.github.naharoo.ostrel.sdk.wire.OutcomeCode.OUTCOME_CODE_UNSPECIFIED) {
      return Optional.empty();
    }
    return Optional.of(valueOf(wire.name()));
  }
}
