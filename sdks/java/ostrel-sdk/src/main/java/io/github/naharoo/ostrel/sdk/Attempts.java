package io.github.naharoo.ostrel.sdk;

import java.util.ArrayList;
import java.util.List;
import java.util.SortedSet;
import java.util.TreeSet;

/**
 * The attempts a responder is running or still owes the node a result for.
 *
 * <p>The responder's thread owns this.
 */
final class Attempts {
  /** What an acknowledgement did to the attempt it was about. */
  enum Acknowledged {
    ACCEPTED,
    REFUSED,
    /** The attempt is none whose result was sent, so nothing changed. */
    UNKNOWN
  }

  /** A result an attempt owes the node. */
  record DueResult(AttemptKey attempt, Reported reported) {}

  private final SortedSet<AttemptKey> running = new TreeSet<>();

  /**
   * @param time the clock the deadlines of handlers and the backoff of results are read from
   * @param wake tells the responder that something happened it must look at
   */
  Attempts(Time time, Runnable wake) {}

  boolean isEmpty() {
    return running.isEmpty();
  }

  /** The attempts the node should hear the responder still holds, by call, branch and number. */
  List<AttemptKey> inFlight() {
    return new ArrayList<>(running);
  }

  /** The node says the attempt is gone: nothing is left to tell it of. */
  void gone(AttemptKey attempt) {
    running.remove(attempt);
  }

  /**
   * Starts the handler of an invocation on a thread of its own, unless the responder already holds
   * that attempt, running or not yet acknowledged.
   *
   * @return whether the attempt was taken
   */
  @SuppressWarnings("DoNotCallSuggester")
  boolean start(Invoked invoked, HandlerEntry handler) {
    throw new UnsupportedOperationException("not built yet");
  }

  /**
   * Records an attempt no handler can run as the failure it is, to be reported like any other
   * result.
   *
   * @return whether the attempt was taken
   */
  @SuppressWarnings("DoNotCallSuggester")
  boolean reportUnrunnable(AttemptKey key, Failed failed) {
    throw new UnsupportedOperationException("not built yet");
  }

  /** Records the end of every handler that finished, which makes its result due. */
  @SuppressWarnings("DoNotCallSuggester")
  void collectFinished() {
    throw new UnsupportedOperationException("not built yet");
  }

  /** The results to send now, each of which then waits for its acknowledgement. */
  @SuppressWarnings("DoNotCallSuggester")
  List<DueResult> dueResults() {
    throw new UnsupportedOperationException("not built yet");
  }

  @SuppressWarnings("DoNotCallSuggester")
  Acknowledged acknowledged(AttemptKey key, boolean accepted, boolean retry) {
    throw new UnsupportedOperationException("not built yet");
  }
}
