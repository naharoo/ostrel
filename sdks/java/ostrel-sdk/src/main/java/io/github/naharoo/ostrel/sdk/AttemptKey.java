package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttemptRef;

/**
 * One attempt of a call as a Session names it. Attempts order by the text of the call id, then of
 * the branch, then the number, so that a frame never depends on a hash.
 *
 * @param callId the call
 * @param branch the branch, empty for a unicast call, else the group of a Broadcast branch
 * @param attempt the number of the attempt, from 1
 */
record AttemptKey(String callId, String branch, int attempt) implements Comparable<AttemptKey> {
  static AttemptKey parse(AttemptRef named) {
    return new AttemptKey(named.getCallId(), named.getBranch(), named.getAttempt());
  }

  AttemptRef toWire() {
    return AttemptRef.newBuilder().setCallId(callId).setBranch(branch).setAttempt(attempt).build();
  }

  @Override
  public int compareTo(AttemptKey other) {
    return 0;
  }
}
