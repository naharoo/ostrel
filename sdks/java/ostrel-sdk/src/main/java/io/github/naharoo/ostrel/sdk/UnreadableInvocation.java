package io.github.naharoo.ostrel.sdk;

import java.util.Optional;

/**
 * An invocation this runtime cannot serve, with as much of it as could be read: an attempt that is
 * named can be reported failed, one that is not can only be dropped.
 *
 * @param attempt the attempt, when it is readable
 * @param regId the registration it names, when that is readable
 * @param fault what could not be read
 * @param message what is wrong with it
 */
record UnreadableInvocation(
    Optional<AttemptKey> attempt, Optional<RegId> regId, Fault fault, String message) {
  /** What of an invocation could not be read. */
  enum Fault {
    NO_ATTEMPT,
    ATTEMPT_UNREADABLE,
    OP_UNREADABLE,
    REGISTRATION_UNREADABLE,
    NO_DEADLINE,
    DEADLINE_NOT_A_TIME,
    TIME_LEFT_NEGATIVE,
    NO_CLIENT,
    EXCHANGE_PATTERN_UNREADABLE,
    NO_REQUEST
  }
}
