package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.Optional;

/** A requested shutdown of the responder, which is asked for once and never taken back. */
final class Shutdown {
  private final Time time;
  private final Mailbox mailbox;
  private final Duration drainTimeout;
  private Moment requestedAt;

  Shutdown(Time time, Mailbox mailbox, Duration drainTimeout) {
    this.time = time;
    this.mailbox = mailbox;
    this.drainTimeout = drainTimeout;
  }

  /** Asks for the shutdown; asking again changes nothing. */
  void request() {
    synchronized (this) {
      if (requestedAt != null) {
        return;
      }
      requestedAt = time.now();
    }
    mailbox.post(new Event.ShutdownRequested());
  }

  /** When the shutdown was requested, which each registration's drain timeout counts from. */
  synchronized Optional<Moment> requestedAt() {
    return Optional.ofNullable(requestedAt);
  }

  /**
   * When the responder stops waiting for its handlers, once a shutdown was requested: the drain
   * timeout of the registration that waits longest.
   */
  synchronized Optional<Moment> deadline() {
    return requestedAt().map(at -> at.plus(drainTimeout));
  }
}
