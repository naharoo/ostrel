package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class EngineProgressTest extends CallingTest {
  @Test
  void aProgressReportRidesOnAHeartbeatThatNamesOnlyItsAttemptOnceTheNodeListsProgress() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture, "progress");
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:g")));
    assertEquals("started:gate:g", behaviours.report());
    fixture.serverSends(Invoking.frame(invoke(CALL, 2, "reporting:40:h")));
    fixture.link.awaitSent(3);
    SessionClientFrame progress = fixture.sent().get(2);
    assertEquals(FrameCase.HEARTBEAT, progress.getFrameCase());
    assertEquals(1, progress.getHeartbeat().getInFlightCount());
    assertEquals(CALL, progress.getHeartbeat().getInFlight(0).getRef().getCallId());
    assertEquals(2, progress.getHeartbeat().getInFlight(0).getRef().getAttempt());
    assertEquals(40, progress.getHeartbeat().getInFlight(0).getProgress().getPercent());
    assertEquals("reporting", progress.getHeartbeat().getInFlight(0).getProgress().getMessage());
    behaviours.release("g");
    behaviours.release("h");
    end(fixture, ended);
  }

  private List<SessionClientFrame> heartbeatsAfterReporting(
      String gate, int percent, String... capabilities) {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture, capabilities);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "reporting:" + percent + ":" + gate)));
    assertEquals("started:reporting:" + percent + ":" + gate, behaviours.report());
    assertEquals("reported:" + percent, behaviours.report());
    fixture.quiet();
    List<SessionClientFrame> heartbeats =
        fixture.sent().stream()
            .filter(frame -> frame.getFrameCase() == FrameCase.HEARTBEAT)
            .toList();
    behaviours.release(gate);
    end(fixture, ended);
    return heartbeats;
  }

  @Test
  void aProgressReportIsNotWrittenToANodeThatDoesNotListIt() {
    assertEquals(1, heartbeatsAfterReporting("listed", 40, "progress").size());
    assertEquals(List.of(), heartbeatsAfterReporting("unlisted", 40));
  }

  @Test
  void aProgressReportOverOneHundredPercentIsDroppedBeforeItIsWritten() {
    assertEquals(
        100,
        heartbeatsAfterReporting("whole", 100, "progress")
            .get(0)
            .getHeartbeat()
            .getInFlight(0)
            .getProgress()
            .getPercent());
    assertEquals(List.of(), heartbeatsAfterReporting("over", 101, "progress"));
  }

  @Test
  void theProgressOfAnAttemptIsSentAtMostOnceASecondAndTheLatestReplacesTheOnesBetween() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture, "progress");
    Moment first = fixture.time.now();
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "steps:a,b")));
    assertEquals("started:steps:a,b", behaviours.report());
    assertEquals("reported:10", behaviours.report());
    fixture.quiet();
    assertEquals(List.of(10), percents(fixture));
    behaviours.release("a");
    assertEquals("reported:30", behaviours.report());
    fixture.quiet();
    assertEquals(List.of(10), percents(fixture), "the next report waits for the gap");
    assertEquals(
        List.of(first.plus(Duration.ofSeconds(1))), fixture.clock.pending(Engine.SESSION_PROGRESS));
    fixture.advance(Duration.ofSeconds(1).minusNanos(1));
    assertEquals(List.of(10), percents(fixture));
    fixture.advance(Duration.ofNanos(1));
    assertEquals(List.of(10, 30), percents(fixture), "the latest report replaced the one between");
    assertEquals(List.of(), fixture.clock.pending(Engine.SESSION_PROGRESS));
    behaviours.release("b");
    end(fixture, ended);
  }

  private static List<Integer> percents(EngineFixture fixture) {
    return fixture.sent().stream()
        .filter(frame -> frame.getFrameCase() == FrameCase.HEARTBEAT)
        .map(frame -> frame.getHeartbeat().getInFlight(0).getProgress().getPercent())
        .toList();
  }
}
