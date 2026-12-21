package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.Optional;

/**
 * A point on the monotonic timeline of a client, as the span since the client started.
 *
 * @param sinceStart the span since the start, never above {@link #HORIZON}
 */
record Moment(Duration sinceStart) implements Comparable<Moment> {
  /** The farthest moment: a wait for a later one is a wait that never ends. */
  static final Duration HORIZON = Duration.ofDays(365L * 200);

  /** The moment the client started. */
  static final Moment START = new Moment(Duration.ZERO);

  static Moment afterStart(Duration span) {
    return new Moment(span);
  }

  /** This moment moved later by {@code span}, stopping at the horizon. */
  Moment plus(Duration span) {
    return checkedPlus(span).orElse(new Moment(HORIZON));
  }

  /** This moment moved later by {@code span}, or nothing when that is beyond the horizon. */
  Optional<Moment> checkedPlus(Duration span) {
    Duration capped = span.compareTo(HORIZON) > 0 ? HORIZON.plusNanos(1) : span;
    Duration sum = sinceStart.plus(capped);
    return sum.compareTo(HORIZON) > 0 ? Optional.empty() : Optional.of(new Moment(sum));
  }

  /** The span from {@code earlier} to this moment, nothing when this moment is not later. */
  Duration since(Moment earlier) {
    return compareTo(earlier) <= 0 ? Duration.ZERO : sinceStart.minus(earlier.sinceStart);
  }

  @Override
  public int compareTo(Moment other) {
    return sinceStart.compareTo(other.sinceStart);
  }
}
