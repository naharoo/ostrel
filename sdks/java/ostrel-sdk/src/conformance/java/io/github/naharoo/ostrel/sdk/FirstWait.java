package io.github.naharoo.ostrel.sdk;

import java.time.Duration;

/** Starts the work of a command of the harness and returns once it is done or has begun to wait. */
final class FirstWait {
  private FirstWait() {}

  /**
   * Work that neither ends nor waits within {@code bound} is left running: the next command is read
   * then, as it would have been without this.
   */
  static void start(Runnable work, Duration bound) {
    Thread thread = Thread.ofVirtual().start(work);
    long deadline = System.nanoTime() + bound.toNanos();
    while (System.nanoTime() - deadline < 0) {
      switch (thread.getState()) {
        case TERMINATED, WAITING, TIMED_WAITING -> {
          return;
        }
        default -> Thread.onSpinWait();
      }
    }
  }
}
