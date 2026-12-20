package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.EngineFixture.welcome;
import static org.junit.jupiter.api.Assertions.assertEquals;

import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class EngineResultRetryTest extends CallingTest {
  @Test
  void
      aResultTheNodeAsksForAgainIsSentAgainAfterABackoffThatDoublesAndNeverExceedsTheHeartbeatInterval() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "hello")));
    fixture.link.awaitSent(3);
    long[] backoffMillis = {100, 200, 400, 800, 1600, 3200, 6400, 7000, 7000};
    int written = 1;
    for (long millis : backoffMillis) {
      Moment now = fixture.time.now();
      fixture.serverSends(Invoking.ack(CALL, 1, false, true));
      assertEquals(
          List.of(now.plus(Duration.ofMillis(millis))),
          fixture.clock.pending(Engine.SESSION_RESULT_RETRY));
      fixture.advance(Duration.ofMillis(millis).minusNanos(1));
      assertEquals(written, results(fixture).size(), "not before the backoff is out");
      fixture.advance(Duration.ofNanos(1));
      written++;
      long expected = written;
      fixture.link.awaitSent(fixture.sent().size());
      assertEquals(expected, results(fixture).size());
      assertEquals(List.of(), fixture.clock.pending(Engine.SESSION_RESULT_RETRY));
    }
    end(fixture, ended);
  }

  @Test
  void
      aResultNobodyAcceptedIsSentAgainAfterTheNextRegisteredOfASessionThatCameAfterTheOneItWasSentOn() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> first = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "x")));
    fixture.link.awaitSent(3);
    end(fixture, first);
    fixture.reconnect();
    CompletableFuture<Ended> second = fixture.serve(true);
    fixture.serverSends(EngineFixture.frame(welcome("s2")));
    fixture.serverSends(EngineFixture.registered("registration", ONE));
    assertEquals(1, results(fixture).size(), "the result is written again on the new Session");
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.RESULT, FrameCase.GRANT),
        fixture.sentKinds().subList(0, 3));
    end(fixture, second);
  }
}
