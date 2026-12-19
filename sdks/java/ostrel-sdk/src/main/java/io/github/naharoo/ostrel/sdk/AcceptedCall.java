package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.Accepted;
import java.time.Duration;
import java.time.Instant;

/**
 * The call Ostrel accepted, as a caller acts on it.
 *
 * @param callId the call a re-attach names and a cancel selects
 * @param deadline when the call ends whatever happens, which bounds every re-attach of it
 * @param attached whether the call joined one an earlier caller had already made
 * @param deprecated whether the contract marks the op deprecated
 * @param keepaliveInterval how often the node serving the call sends a keepalive, kept between the
 *     shortest and the longest interval a caller believes, and the default when the node named none
 * @param upCredits the grant of the channel up in items, an unsigned 32-bit number; 0 where the
 *     call has no up
 * @param upCreditBytes the same grant in bytes, an unsigned 64-bit number
 */
record AcceptedCall(
    CallId callId,
    Instant deadline,
    boolean attached,
    boolean deprecated,
    Duration keepaliveInterval,
    int upCredits,
    long upCreditBytes) {
  static final Duration DEFAULT_KEEPALIVE_INTERVAL = Duration.ofSeconds(30);
  private static final Duration SHORTEST_KEEPALIVE_INTERVAL = Duration.ofSeconds(1);
  private static final Duration LONGEST_KEEPALIVE_INTERVAL = Duration.ofHours(1);
  private static final long EARLIEST_SECOND = -62_135_596_800L;
  private static final long LATEST_SECOND = 253_402_300_799L;

  /** The call a frame accepts, or what is wrong with the frame. */
  static Either<AcceptedCall, ProtocolViolation> of(Accepted frame) {
    CallId id;
    try {
      id = CallId.parse(frame.getCallId());
    } catch (IllegalArgumentException notACallId) {
      return Either.right(ProtocolViolation.acceptedNotACallId(frame.getCallId()));
    }
    if (!frame.hasDeadline()) {
      return Either.right(ProtocolViolation.acceptedWithoutDeadline());
    }
    com.google.protobuf.Timestamp at = frame.getDeadline();
    if (at.getSeconds() < EARLIEST_SECOND
        || at.getSeconds() > LATEST_SECOND
        || at.getNanos() < 0
        || at.getNanos() > 999_999_999) {
      return Either.right(ProtocolViolation.acceptedDeadlineNotATime());
    }
    return Either.left(
        new AcceptedCall(
            id,
            Instant.ofEpochSecond(at.getSeconds(), at.getNanos()),
            frame.getAttached(),
            frame.getDeprecated(),
            keepalive(frame),
            frame.getUpCredits(),
            frame.getUpCreditBytes()));
  }

  private static Duration keepalive(Accepted frame) {
    if (!frame.hasKeepaliveInterval()) {
      return DEFAULT_KEEPALIVE_INTERVAL;
    }
    Duration named =
        Duration.ofSeconds(
            frame.getKeepaliveInterval().getSeconds(), frame.getKeepaliveInterval().getNanos());
    if (named.isZero() || named.isNegative()) {
      return DEFAULT_KEEPALIVE_INTERVAL;
    }
    if (named.compareTo(SHORTEST_KEEPALIVE_INTERVAL) < 0) {
      return SHORTEST_KEEPALIVE_INTERVAL;
    }
    return named.compareTo(LONGEST_KEEPALIVE_INTERVAL) > 0 ? LONGEST_KEEPALIVE_INTERVAL : named;
  }
}
