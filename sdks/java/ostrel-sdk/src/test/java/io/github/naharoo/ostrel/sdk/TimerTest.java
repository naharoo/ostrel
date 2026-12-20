package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.time.Instant;
import java.util.List;
import org.junit.jupiter.api.Test;

class TimerTest {
  private static final Wait WAIT = Wait.named("test-timer");

  private final ManualTime clock = ManualTime.startingAt(Instant.parse("2026-12-19T10:00:00Z"));
  private final Time time = clock.time();
  private final Mailbox mailbox = new Mailbox();

  private static Moment at(long seconds) {
    return Moment.START.plus(Duration.ofSeconds(seconds));
  }

  private Event.Due due() {
    return (Event.Due) mailbox.take();
  }

  @Test
  void aTimerTellsTheMailboxWhenItsMomentComesAndNotBefore() {
    Timer timer = new Timer(time, mailbox, WAIT);
    timer.at(at(5));
    clock.advance(Duration.ofSeconds(4));
    assertFalse(mailbox.hasEvents());
    clock.advance(Duration.ofSeconds(1));
    Event.Due due = due();
    assertSame(timer, due.timer());
    assertTrue(timer.isCurrent(due));
  }

  private static void assertSame(Object expected, Object actual) {
    org.junit.jupiter.api.Assertions.assertSame(expected, actual);
  }

  @Test
  void aTimerSetAgainIsTheOneThatCounts() {
    Timer timer = new Timer(time, mailbox, WAIT);
    timer.at(at(5));
    timer.at(at(9));
    assertEquals(List.of(at(9)), clock.pending(WAIT));
    clock.advance(Duration.ofSeconds(9));
    Event.Due due = due();
    assertTrue(timer.isCurrent(due));
    assertFalse(mailbox.hasEvents());
  }

  @Test
  void aCancelledTimerTellsNothingAndWhatItAlreadyToldIsNoLongerCurrent() {
    Timer timer = new Timer(time, mailbox, WAIT);
    timer.at(at(5));
    timer.cancel();
    assertEquals(List.of(), clock.pending(WAIT));
    clock.advance(Duration.ofSeconds(6));
    assertFalse(mailbox.hasEvents());

    timer.at(at(7));
    clock.advance(Duration.ofSeconds(1));
    Event.Due told = due();
    timer.cancel();
    assertFalse(timer.isCurrent(told));
  }

  @Test
  void whatAnotherTimerToldIsNotCurrentForThisOne() {
    Timer mine = new Timer(time, mailbox, WAIT);
    Timer other = new Timer(time, mailbox, WAIT);
    mine.at(at(100));
    other.at(at(1));
    clock.advance(Duration.ofSeconds(1));
    Event.Due told = due();
    assertFalse(mine.isCurrent(told));
    assertTrue(other.isCurrent(told));
  }

  @Test
  void aTickerTicksEveryPeriodFromItsFirstMoment() {
    Timer timer = new Timer(time, mailbox, WAIT);
    Ticker ticker = new Ticker(time, timer, Duration.ofSeconds(2));
    ticker.start(at(2));
    assertEquals(List.of(at(2)), clock.pending(WAIT));
    clock.advance(Duration.ofSeconds(2));
    assertTrue(timer.isCurrent(due()));
    ticker.ticked();
    assertEquals(List.of(at(4)), clock.pending(WAIT));
  }

  @Test
  void aTickWokenMoreThanTheSkewLateHasMissedItsMomentAndTheNextIsAWholePeriodFromTheWake() {
    Timer timer = new Timer(time, mailbox, WAIT);
    Ticker ticker = new Ticker(time, timer, Duration.ofSeconds(2));
    ticker.start(at(2));
    clock.advance(Duration.ofSeconds(3));
    due();
    ticker.ticked();
    assertEquals(List.of(at(5)), clock.pending(WAIT));
  }

  @Test
  void aTickWokenExactlyTheSkewLateIsOnTimeAndOneJustPastItIsNot() {
    Timer timer = new Timer(time, mailbox, WAIT);
    Ticker ticker = new Ticker(time, timer, Duration.ofSeconds(2));
    ticker.start(at(2));
    clock.advance(Duration.ofSeconds(2).plusMillis(5));
    due();
    ticker.ticked();
    assertEquals(List.of(at(4)), clock.pending(WAIT));

    clock.advance(Duration.ofSeconds(2).plusMillis(5).plusNanos(1));
    due();
    ticker.ticked();
    assertEquals(List.of(clockNowPlus(Duration.ofSeconds(2))), clock.pending(WAIT));
  }

  private Moment clockNowPlus(Duration span) {
    return time.now().plus(span);
  }

  @Test
  void aResetMakesTheNextTickAWholePeriodFromNowAndAStopTicksNoMore() {
    Timer timer = new Timer(time, mailbox, WAIT);
    Ticker ticker = new Ticker(time, timer, Duration.ofSeconds(2));
    ticker.start(at(2));
    clock.advance(Duration.ofSeconds(1));
    ticker.reset();
    assertEquals(List.of(at(3)), clock.pending(WAIT));
    ticker.stop();
    assertEquals(List.of(), clock.pending(WAIT));
  }
}
