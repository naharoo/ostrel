package io.github.naharoo.ostrel.sdk;

import java.util.concurrent.CompletableFuture;

/**
 * One named timer of an actor: it tells the mailbox when its moment comes. Setting it again or
 * cancelling it outdates what it told before, so a late event of a timer that was set again is not
 * taken for the new one.
 */
final class Timer {
  private final Time time;
  private final Mailbox mailbox;
  private final Wait wait;
  private long generation;
  private CompletableFuture<Void> pending;

  Timer(Time time, Mailbox mailbox, Wait wait) {
    this.time = time;
    this.mailbox = mailbox;
    this.wait = wait;
  }

  /** Sets the timer to come due at {@code moment}, instead of any moment it was set to. */
  @SuppressWarnings("FutureReturnValueIgnored")
  synchronized void at(Moment moment) {
    cancelPending();
    long setting = ++generation;
    CompletableFuture<Void> sleep = time.timer(wait, moment);
    pending = sleep;
    sleep.whenComplete((done, cancelled) -> {
      if (cancelled == null) {
        mailbox.post(new Event.Due(this, setting));
      }
    });
  }

  synchronized void cancel() {
    cancelPending();
    generation++;
  }

  /** Whether {@code due} is of the setting the timer holds now. */
  synchronized boolean isCurrent(Event.Due due) {
    return due.timer() == this && due.generation() == generation;
  }

  private void cancelPending() {
    if (pending != null) {
      pending.cancel(false);
      pending = null;
    }
  }
}
