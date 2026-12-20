package io.github.naharoo.ostrel.sdk;

import java.util.ArrayList;
import java.util.List;
import java.util.SortedSet;
import java.util.TreeSet;

/** The attempts a responder is running, which a Session tells the node of. */
final class Attempts {
  private final SortedSet<AttemptKey> running = new TreeSet<>();

  void begin(AttemptKey attempt) {
    running.add(attempt);
  }

  void end(AttemptKey attempt) {
    running.remove(attempt);
  }

  /** The node says the attempt is gone: nothing is left to tell it of. */
  void gone(AttemptKey attempt) {
    running.remove(attempt);
  }

  /** The attempts in flight, by call, then branch, then number. */
  List<AttemptKey> inFlight() {
    return new ArrayList<>(running);
  }

  boolean isEmpty() {
    return running.isEmpty();
  }
}
