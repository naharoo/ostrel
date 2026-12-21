package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.concurrent.ThreadLocalRandom;

/**
 * The full-jitter wait after consecutive failures: a draw below a window that doubles from 100 ms
 * to 10 s.
 */
final class Backoff {
  private static final Duration FIRST_WINDOW = Duration.ofMillis(100);
  private static final Duration CAP = Duration.ofSeconds(10);
  private static final int FAILURES_AT_CAP = 8;

  /** Chooses a wait inside a window. */
  @FunctionalInterface
  interface Draw {
    Duration draw(Duration window);
  }

  private final Draw draw;

  private Backoff(Draw draw) {
    this.draw = draw;
  }

  /** A backoff whose waits are drawn uniformly. */
  static Backoff uniform() {
    return new Backoff(
        window -> Duration.ofNanos(ThreadLocalRandom.current().nextLong(window.toNanos() + 1)));
  }

  /** A backoff whose waits {@code draw} chooses, so that a test fixes them. */
  static Backoff drawnBy(Draw draw) {
    return new Backoff(draw);
  }

  /** The window of the wait after {@code failures} consecutive failures. */
  static Duration window(int failures) {
    if (failures < 1) {
      throw new IllegalArgumentException("a backoff follows at least one failure, not " + failures);
    }
    return failures >= FAILURES_AT_CAP ? CAP : FIRST_WINDOW.multipliedBy(1L << (failures - 1));
  }

  /** How long to wait after {@code failures} consecutive failures. */
  Duration after(int failures) {
    Duration window = window(failures);
    Duration drawn = draw.draw(window);
    if (drawn.isNegative()) {
      return Duration.ZERO;
    }
    return drawn.compareTo(window) > 0 ? window : drawn;
  }
}
