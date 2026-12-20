package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertDoesNotThrow;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.Registrations.Declared;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import org.junit.jupiter.api.Test;

/** The detector that makes a wait for a handler or a frame fail at once when nothing can come. */
class DetectorTest extends CallingTest {
  @Test
  void aReportNothingCanStillProduceFailsAtOnceAndNamesWhatDidNotArrive() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    assertTrue(fixture.nothingMoreWillHappen());
    AssertionError failure = assertThrows(AssertionError.class, behaviours::report);
    assertEquals(
        "no handler said anything, and none can: the engine is idle and every one of the 0"
            + " handlers started is ended or blocked",
        failure.getMessage());
    end(fixture, ended);
  }

  @Test
  void aFrameNothingCanStillWriteFailsAtOnceAndNamesTheCount() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    int written = fixture.sent().size();
    AssertionError failure =
        assertThrows(AssertionError.class, () -> fixture.link.awaitSent(written + 1));
    assertEquals(
        "expected "
            + (written + 1)
            + " frames written, saw "
            + written
            + ", and the engine is idle with no handler running",
        failure.getMessage());
    end(fixture, ended);
  }

  @Test
  void aHandlerThatWokeTheEngineBetweenTheTwoObservationsDoesNotMakeAWaitGiveUp() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:g")));
    assertEquals("started:gate:g", behaviours.report());
    fixture.quiet();
    int written = fixture.sent().size();
    AtomicBoolean held = new AtomicBoolean();
    fixture.actBetweenObservations(() -> {
      if (held.compareAndSet(false, true)) {
        behaviours.release("g");
        fixture.awaitHandlersEnded(1);
      }
    });
    assertDoesNotThrow(
        () -> fixture.link.awaitSent(written + 1),
        "the wait gave up on the result of a handler that had already woken the engine: the mailbox"
            + " was read before the wake and the handlers after it, so neither reading was of the"
            + " state the other saw");
    assertEquals("released:g", results(fixture).get(0).getPayload().toStringUtf8());
    end(fixture, ended);
  }

  @Test
  void aHandlerReleasedButNotYetObservedIsNotCountedAsParked() throws InterruptedException {
    CompletableFuture<Void> gate = new CompletableFuture<>();
    CountDownLatch inBody = new CountDownLatch(1);
    CountDownLatch proceed = new CountDownLatch(1);
    HandlerEntry holding =
        HandlerEntry.rawUnary(
            OP,
            (ctx, request) -> {
              behaviours.enter();
              behaviours.say("started");
              behaviours.blockedUntil(
                  gate::isDone,
                  () -> {
                    inBody.countDown();
                    try {
                      proceed.await();
                    } catch (InterruptedException cut) {
                      Thread.currentThread().interrupt();
                    }
                    return null;
                  });
              behaviours.say("released");
              return "done".getBytes(StandardCharsets.UTF_8);
            });
    EngineFixture fixture =
        behaviours.observed(
            new EngineFixture(
                Registrations.of(
                    List.of(
                        new Declared(
                            RegistrationTest.draft("g1", 1),
                            Handlers.forContract(
                                HandlersTest.HASH, new byte[] {1, 2, 3}, holding)))),
                Duration.ofSeconds(30)));
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "x")));
    assertEquals("started", behaviours.report());
    assertTrue(inBody.await(Background.FAILURE_BOUND_SECONDS, TimeUnit.SECONDS));
    assertTrue(
        fixture.nothingMoreWillHappen(), "blocked on a gate nobody opened: nothing can come");
    gate.complete(null);
    assertFalse(
        fixture.nothingMoreWillHappen(),
        "the gate is open and the handler has not seen it: something can still come");
    CompletableFuture<String> waiting = Background.run(behaviours::report);
    assertFalse(waiting.isDone());
    proceed.countDown();
    assertEquals("released", Background.await(waiting));
    fixture.link.awaitSent(3);
    assertEquals("done", results(fixture).get(0).getPayload().toStringUtf8());
    end(fixture, ended);
  }
}
