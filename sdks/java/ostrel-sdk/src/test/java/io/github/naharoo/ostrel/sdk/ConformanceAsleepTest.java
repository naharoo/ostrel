package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTimeoutPreemptively;

import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class ConformanceAsleepTest {
  private static final Wait SILENCE = Wait.named("sdk-keepalive-silence");
  private static final Wait HEARTBEAT = Wait.named("sdk-session-heartbeat");
  private static final Duration LIMIT = Duration.ofSeconds(20);

  private final ConformanceClock clock = new ConformanceClock();

  private final List<CompletableFuture<Void>> timers = new ArrayList<>();

  private void arm(Wait wait) {
    timers.add(clock.sleepUntil(wait, clock.now().plus(Duration.ofSeconds(5))));
  }

  private CompletableFuture<Void> asking(String name, int count) {
    return Background.run(() -> {
      try {
        clock.begun(name, count);
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
      }
      return null;
    });
  }

  @Test
  void beganWaitsUntilTheWantedNumberOfTimersBeganInAll() {
    CompletableFuture<Void> asking = asking(SILENCE.toString(), 2);

    arm(SILENCE);
    Background.awaitParked(asking);
    assertFalse(asking.isDone());

    arm(SILENCE);
    Background.await(asking);
  }

  @Test
  void aTimerHasBegunWhenItIsArmedWhetherOrNotAnythingEverAwaitsIt() {
    arm(SILENCE);

    assertEquals(Map.of(SILENCE.toString(), 1), clock.waits().get("began"));
    Background.await(asking(SILENCE.toString(), 1));
  }

  @Test
  void aTimerThatBeganAndWasDroppedBeforeAnAdvanceStillCountsAsBegun() {
    arm(SILENCE);
    timers.get(0).cancel(false);
    clock.advance(Duration.ZERO);

    CompletableFuture<Void> asking = asking(SILENCE.toString(), 2);
    Background.awaitParked(asking);
    assertFalse(asking.isDone());

    arm(SILENCE);
    Background.await(asking);
  }

  @Test
  void beganCountsOnlyTheWaitItNames() {
    arm(HEARTBEAT);
    CompletableFuture<Void> asking = asking(SILENCE.toString(), 1);

    Background.awaitParked(asking);
    assertFalse(asking.isDone());
    arm(SILENCE);
    Background.await(asking);
  }

  @Test
  void beganOfZeroIsRefused() {
    ConformanceDriver.Refused refused = refusedFor(Map.of("began", 0L));

    assertEquals("`began` is a positive whole number", ((Map<?, ?>) refused.body).get("message"));
    assertEquals("argument", ((Map<?, ?>) refused.body).get("kind"));
  }

  @Test
  void beganThatIsNoNumberIsRefused() {
    ConformanceDriver.Refused refused = refusedFor(Map.of("began", "two"));

    assertEquals("`began` is a positive whole number", ((Map<?, ?>) refused.body).get("message"));
  }

  @Test
  void countAndBeganTogetherAreRefused() {
    ConformanceDriver.Refused refused = refusedFor(Map.of("count", 1L, "began", 2L));

    assertEquals("`count` and `began` are alternatives", ((Map<?, ?>) refused.body).get("message"));
  }

  private ConformanceDriver.Refused refusedFor(Map<String, Object> arguments) {
    Map<String, Object> command = new java.util.HashMap<>(arguments);
    command.put("wait", SILENCE.toString());
    return assertTimeoutPreemptively(
        LIMIT,
        () ->
            assertThrows(
                ConformanceDriver.Refused.class, () -> ConformanceDriver.settle(clock, command)));
  }
}
