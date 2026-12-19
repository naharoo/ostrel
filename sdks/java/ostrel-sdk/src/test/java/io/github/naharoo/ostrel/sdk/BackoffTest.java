package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import org.junit.jupiter.api.Test;

class BackoffTest {
  /** A draw that answers the whole window, and remembers every window it was asked for. */
  private static final class WholeWindow implements Backoff.Draw {
    final List<Duration> windows = new ArrayList<>();

    @Override
    public Duration draw(Duration window) {
      windows.add(window);
      return window;
    }
  }

  @Test
  void theWindowDoublesWithEveryConsecutiveFailure() {
    WholeWindow draw = new WholeWindow();
    Backoff backoff = Backoff.drawnBy(draw);

    List<Duration> waits = new ArrayList<>();
    for (int failures = 1; failures <= 8; failures++) {
      waits.add(backoff.after(failures));
    }

    assertEquals(
        List.of(
            Duration.ofMillis(100),
            Duration.ofMillis(200),
            Duration.ofMillis(400),
            Duration.ofMillis(800),
            Duration.ofMillis(1600),
            Duration.ofMillis(3200),
            Duration.ofMillis(6400),
            Duration.ofSeconds(10)),
        waits);
  }

  @Test
  void noNumberOfFailuresGrowsTheWindowPastTenSeconds() {
    Backoff backoff = Backoff.drawnBy(new WholeWindow());

    assertEquals(Duration.ofSeconds(10), backoff.after(9));
    assertEquals(Duration.ofSeconds(10), backoff.after(40));
    assertEquals(Duration.ofSeconds(10), backoff.after(Integer.MAX_VALUE));
  }

  @Test
  void aDrawThatAnswersMoreThanItsWindowIsBoundedByIt() {
    Backoff backoff = Backoff.drawnBy(window -> window.plusSeconds(60));

    assertEquals(Duration.ofMillis(100), backoff.after(1));
    assertEquals(Duration.ofSeconds(10), backoff.after(30));
  }

  @Test
  void aDrawOfNoTimeWaitsNoTime() {
    assertEquals(Duration.ZERO, Backoff.drawnBy(window -> Duration.ZERO).after(3));
  }

  @Test
  void theDrawIsAskedForTheWindowOfTheFailure() {
    WholeWindow draw = new WholeWindow();

    Backoff.drawnBy(draw).after(3);

    assertEquals(List.of(Duration.ofMillis(400)), draw.windows);
  }

  @Test
  void zeroFailuresIsNoFailure() {
    IllegalArgumentException refused =
        assertThrows(IllegalArgumentException.class, () -> Backoff.uniform().after(0));

    assertEquals("a backoff follows at least one failure, not 0", refused.getMessage());
  }

  @Test
  void theUniformDrawStaysInsideItsWindow() {
    Backoff backoff = Backoff.uniform();

    for (int failures = 1; failures <= 12; failures++) {
      Duration wait = backoff.after(failures);
      Duration window = Backoff.window(failures);
      assertEquals(
          true,
          wait.compareTo(window) <= 0 && !wait.isNegative(),
          "failure " + failures + " waited " + wait);
    }
  }
}
