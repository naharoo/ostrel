package io.github.naharoo.ostrel.sdk;

import java.util.OptionalInt;

/**
 * The credits a node holds for one registration, as far as the responder can know them. A credit is
 * a promise to take one invocation, so the responder grants only what its capacity leaves free: the
 * credits the node still holds and the attempts in flight together never exceed it.
 */
final class Credits {
  private final int capacity;
  private long heldByTheNode;

  Credits(int capacity) {
    this.capacity = capacity;
  }

  /** The credits to grant now, given the attempts in flight; they count as held by the node. */
  OptionalInt nextGrant(int inFlight) {
    long free = Math.max(0L, (long) capacity - inFlight - heldByTheNode);
    if (free == 0) {
      return OptionalInt.empty();
    }
    heldByTheNode += free;
    return OptionalInt.of((int) free);
  }

  /**
   * The node claimed an invocation, which uses one of its credits.
   *
   * @throws SessionViolation if the node held none
   */
  void invoked() throws SessionViolation {
    if (heldByTheNode == 0) {
      throw new SessionViolation(
          SessionViolation.Kind.CREDITS,
          "the node sent an invocation the responder granted no credit for");
    }
    heldByTheNode--;
  }

  /** Credits are kept per node: a node that takes over holds none until it is granted some. */
  void newSession() {
    heldByTheNode = 0;
  }
}
