package io.github.naharoo.ostrel.sdk;

import java.util.Optional;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * The latest progress of one attempt that was not sent yet, and the wake that tells the responder
 * there is some.
 */
final class ProgressSlot {
  private final Runnable wake;
  private final AtomicBoolean refusalLogged = new AtomicBoolean();
  private Progress latest;

  ProgressSlot(Runnable wake) {
    this.wake = wake;
  }

  void record(Progress progress) {
    synchronized (this) {
      latest = progress;
    }
    wake.run();
  }

  synchronized Optional<Progress> take() {
    Optional<Progress> taken = Optional.ofNullable(latest);
    latest = null;
    return taken;
  }

  synchronized boolean isWaiting() {
    return latest != null;
  }

  /** Whether this is the first report of the invocation that was refused. */
  boolean firstRefusal() {
    return refusalLogged.compareAndSet(false, true);
  }
}
