package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttemptRef;
import java.util.Comparator;

/**
 * One attempt of a call as a Session names it. Attempts order by the text of the call id, then of
 * the branch, then the number, so that a frame never depends on a hash.
 *
 * @param callId the call
 * @param branch the branch, empty for a unicast call, else the group of a Broadcast branch
 * @param attempt the number of the attempt, from 1, an unsigned 32-bit number
 */
record AttemptKey(String callId, String branch, int attempt) implements Comparable<AttemptKey> {
  private static final Comparator<AttemptKey> ORDER =
      Comparator.comparing(AttemptKey::callId)
          .thenComparing(AttemptKey::branch)
          .thenComparing(AttemptKey::attempt, Integer::compareUnsigned);

  /**
   * Reads the attempt a frame names.
   *
   * @throws IllegalArgumentException if it names none; the message is the text it named it by
   */
  static AttemptKey parse(AttemptRef named) {
    try {
      CallId.parse(named.getCallId());
      if (!named.getBranch().isEmpty()) {
        GroupName.parse(named.getBranch());
      }
      if (named.getAttempt() == 0) {
        throw new IllegalArgumentException("an attempt is numbered from 1");
      }
    } catch (IllegalArgumentException unreadable) {
      throw new IllegalArgumentException(
          named.getCallId()
              + "/"
              + named.getBranch()
              + "/"
              + Integer.toUnsignedString(named.getAttempt()),
          unreadable);
    }
    return new AttemptKey(named.getCallId(), named.getBranch(), named.getAttempt());
  }

  AttemptRef toWire() {
    return AttemptRef.newBuilder().setCallId(callId).setBranch(branch).setAttempt(attempt).build();
  }

  @Override
  public int compareTo(AttemptKey other) {
    return ORDER.compare(this, other);
  }
}
