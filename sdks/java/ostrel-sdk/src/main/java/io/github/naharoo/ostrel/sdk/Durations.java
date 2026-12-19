package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.Optional;

/** The one place a span becomes the protobuf duration of the wire and back. */
// A protobuf duration is exactly the whole seconds and the nanoseconds of the second that
// Duration#getSeconds and Duration#getNano give.
@SuppressWarnings({"JavaDurationGetSecondsToToSeconds", "JavaDurationGetSecondsGetNano"})
final class Durations {
  private Durations() {}

  static com.google.protobuf.Duration toProto(Duration span) {
    return com.google.protobuf.Duration.newBuilder()
        .setSeconds(span.getSeconds())
        .setNanos(span.getNano())
        .build();
  }

  static Duration ofProto(com.google.protobuf.Duration wire) {
    return Duration.ofSeconds(wire.getSeconds(), wire.getNanos());
  }

  /**
   * {@code span} without its sub-microsecond digits, which is the unit of every time on the wire,
   * or nothing when less than a microsecond is left.
   */
  static Optional<Duration> wholeMicroseconds(Duration span) {
    Duration whole = Duration.ofSeconds(span.getSeconds(), (span.getNano() / 1000) * 1000L);
    return whole.isNegative() || whole.isZero() ? Optional.empty() : Optional.of(whole);
  }
}
