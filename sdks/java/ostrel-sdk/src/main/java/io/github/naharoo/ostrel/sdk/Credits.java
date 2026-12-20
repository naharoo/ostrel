package io.github.naharoo.ostrel.sdk;

import java.util.OptionalInt;

/**
 * The credits a node holds for one registration, as far as the responder can know them. A credit is
 * a promise to take one invocation, so the responder grants only what its capacity leaves free: the
 * credits the node still holds and the attempts in flight together never exceed it.
 */
final class Credits {
  Credits(int capacity) {}

  /** The credits to grant now, given the attempts in flight; they count as held by the node. */
  OptionalInt nextGrant(int inFlight) {
    return OptionalInt.empty();
  }

  /** The node claimed an invocation, which uses one of its credits. */
  void invoked() throws SessionViolation {}

  /** Credits are kept per node: a node that takes over holds none until it is granted some. */
  void newSession() {}
}
