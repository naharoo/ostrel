package io.github.naharoo.ostrel.sdk;

import java.time.Duration;

/**
 * A timer that ticks every period from its first moment, none of which is made up for after a
 * missed one: ticks fall at the first moment plus whole periods, and a tick woken later than the
 * skew a runtime allows has missed its moment, so the next one is a whole period from the wake.
 */
final class Ticker {
  private static final Duration TICK_SKEW = Duration.ofMillis(5);

  private final Time time;
  private final Timer timer;
  private final Duration period;
  private Moment next;

  Ticker(Time time, Timer timer, Duration period) {
    this.time = time;
    this.timer = timer;
    this.period = period;
  }

  void start(Moment first) {
    next = first;
    timer.at(next);
  }

  /** The tick came: sets the next one. */
  void ticked() {
    Moment due = next;
    Moment now = time.now();
    next = now.since(due).compareTo(TICK_SKEW) > 0 ? now.plus(period) : due.plus(period);
    timer.at(next);
  }

  /** Makes the next tick a whole period from now. */
  void reset() {
    next = time.now().plus(period);
    timer.at(next);
  }

  void stop() {
    timer.cancel();
  }
}
