package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class MomentTest {
  @Test
  void theStartIsNoTimeAfterTheStart() {
    assertEquals(Duration.ZERO, Moment.START.sinceStart());
  }

  @Test
  void aMomentIsLaterByWhatIsAddedToIt() {
    assertEquals(
        Moment.afterStart(Duration.ofSeconds(5)),
        Moment.START.plus(Duration.ofSeconds(2)).plus(Duration.ofSeconds(3)));
  }

  @Test
  void momentsAreOrderedByTheirDistanceFromTheStart() {
    assertTrue(
        Moment.afterStart(Duration.ofMillis(1)).compareTo(Moment.afterStart(Duration.ofMillis(2)))
            < 0);
    assertEquals(
        0,
        Moment.afterStart(Duration.ofMillis(2)).compareTo(Moment.afterStart(Duration.ofMillis(2))));
  }

  @Test
  void aSpanFromTheLaterToTheEarlierMomentIsZero() {
    Moment earlier = Moment.afterStart(Duration.ofSeconds(1));
    Moment later = Moment.afterStart(Duration.ofSeconds(4));

    assertEquals(Duration.ofSeconds(3), later.since(earlier));
    assertEquals(Duration.ZERO, earlier.since(later));
  }

  @Test
  void aSpanBeyondTheHorizonIsNoMoment() {
    assertEquals(Optional.empty(), Moment.START.checkedPlus(Moment.HORIZON.plusNanos(1)));
  }

  @Test
  void theHorizonItselfIsAMoment() {
    assertEquals(
        Optional.of(Moment.afterStart(Moment.HORIZON)), Moment.START.checkedPlus(Moment.HORIZON));
  }

  @Test
  void addingBeyondTheHorizonStopsAtTheHorizon() {
    assertEquals(
        Moment.afterStart(Moment.HORIZON), Moment.START.plus(Duration.ofSeconds(Long.MAX_VALUE)));
  }
}
