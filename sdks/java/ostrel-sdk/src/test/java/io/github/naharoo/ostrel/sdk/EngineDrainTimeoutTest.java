package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.EngineFixture.at;
import static io.github.naharoo.ostrel.sdk.EngineFixture.welcome;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.Registrations.Declared;
import io.github.naharoo.ostrel.sdk.wire.Result;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import java.time.Duration;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CountDownLatch;
import org.junit.jupiter.api.Test;

class EngineDrainTimeoutTest extends CallingTest {
  private static final Duration DRAIN = Duration.ofSeconds(5);
  private static final RegId TWO = RegistrationsTest.TWO;
  private static final String CALL_TWO = "c_01950000-0000-7000-8000-000000000002";

  private EngineFixture fixture() {
    Draft draft = RegistrationTest.draft("g1", 2);
    draft.drainTimeout = DRAIN;
    return behaviours.observed(
        new EngineFixture(
            Registrations.of(List.of(new Declared(draft, behaviours.handlers(OP)))), DRAIN));
  }

  private CompletableFuture<Ended> drainingWith(EngineFixture fixture) {
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE);
    return ended;
  }

  @Test
  void aHandlerStillRunningWhenTheDrainTimeoutPassesIsStoppedAndItsAttemptReportedFailed() {
    EngineFixture fixture = fixture();
    CompletableFuture<Ended> ended = drainingWith(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:g")));
    assertEquals("started:gate:g", behaviours.report());
    fixture.shutdown.request();
    fixture.quiet();
    assertEquals(List.of(at(DRAIN)), fixture.clock.pending(Engine.SESSION_DRAIN));
    fixture.advance(DRAIN.minusNanos(1));
    assertEquals(List.of(), results(fixture), "the handler is left running until its timeout");
    assertTrue(behaviours.quiet());
    fixture.advance(Duration.ofNanos(1));
    assertEquals("cancelled:the responder's drain timeout passed", behaviours.report());
    Result result = results(fixture).get(0);
    assertEquals(Result.ResultCase.FAILURE, result.getResultCase());
    assertEquals(
        "the responder stopped before the handler finished", result.getFailure().getDetail());
    assertEquals("DRAIN_TIMEOUT", result.getFailure().getDetailCode());
    assertEquals(
        List.of(
            FrameCase.REGISTER,
            FrameCase.GRANT,
            FrameCase.DRAIN,
            FrameCase.RESULT,
            FrameCase.DEREGISTER),
        fixture.sentKinds());
    assertTrue(fixture.link.halfClosed());
    fixture.link.serverEnds(new RpcStatus(RpcCode.OK, "", true, false));
    assertEquals(new Ended.Drained(), Background.await(ended));
  }

  @Test
  void aResultTheHandlerAlreadyReturnedIsNotFailedByTheDrainTimeoutWhileOneStillRunningIs() {
    EngineFixture fixture = fixture();
    CompletableFuture<Ended> ended = drainingWith(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "returned")));
    fixture.link.awaitSent(3);
    fixture.serverSends(Invoking.frame(invoke(CALL_TWO, 1, "gate:g")));
    assertEquals("started:returned", behaviours.report());
    assertEquals("started:gate:g", behaviours.report());
    fixture.shutdown.request();
    fixture.advance(DRAIN);
    assertEquals("cancelled:the responder's drain timeout passed", behaviours.report());
    List<Result> results = results(fixture);
    assertEquals(2, results.size());
    assertEquals("returned", results.get(0).getPayload().toStringUtf8());
    assertEquals(Result.ResultCase.FAILURE, results.get(1).getResultCase());
    assertEquals(CALL_TWO, results.get(1).getRef().getCallId());
    assertFalse(ended.isCompletedExceptionally());
    fixture.link.serverEnds(new RpcStatus(RpcCode.OK, "", true, false));
    Background.await(ended);
  }

  @Test
  void aHandlerThatIgnoresTheStopSignalAndBlocksIsInterruptedWhenTheDrainTimeoutPasses() {
    CountDownLatch never = new CountDownLatch(1);
    HandlerEntry blocking =
        HandlerEntry.rawUnary(
            OP,
            (ctx, request) -> {
              Thread self = Thread.currentThread();
              behaviours.enter();
              behaviours.say("started");
              boolean interrupted =
                  behaviours.blockedUntil(
                      () -> self.getState() != Thread.State.WAITING,
                      () -> {
                        try {
                          never.await();
                          return false;
                        } catch (InterruptedException cut) {
                          return true;
                        }
                      });
              behaviours.say(interrupted ? "interrupted" : "released");
              throw ctx.cancelledError();
            });
    Draft draft = RegistrationTest.draft("g1", 1);
    draft.drainTimeout = DRAIN;
    EngineFixture fixture =
        behaviours.observed(
            new EngineFixture(
                Registrations.of(
                    List.of(
                        new Declared(
                            draft,
                            Handlers.forContract(
                                HandlersTest.HASH, new byte[] {1, 2, 3}, blocking)))),
                DRAIN));
    CompletableFuture<Ended> ended = drainingWith(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "x")));
    assertEquals("started", behaviours.report());
    fixture.shutdown.request();
    fixture.advance(DRAIN);
    assertEquals("interrupted", behaviours.report());
    fixture.link.serverEnds(new RpcStatus(RpcCode.OK, "", true, false));
    Background.await(ended);
  }

  @Test
  void onlyTheAttemptsOfARegistrationWhoseDrainTimeoutPassedAreFailedWhenAnotherStillWaits() {
    Draft quick = RegistrationTest.draft("g1", 1);
    quick.drainTimeout = DRAIN;
    Draft slow = RegistrationTest.draft("g2", 1);
    slow.drainTimeout = DRAIN.multipliedBy(2);
    EngineFixture fixture =
        behaviours.observed(
            new EngineFixture(
                Registrations.of(
                    List.of(
                        new Declared(quick, behaviours.handlers(OP)),
                        new Declared(slow, behaviours.handlers("b.v1.S/M")))),
                DRAIN.multipliedBy(2)));
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE, TWO);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:quick")));
    fixture.serverSends(
        Invoking.frame(invoke(CALL_TWO, 1, "gate:slow").setOp("b.v1.S/M").setRegId(TWO.value())));
    String firstStart = behaviours.report();
    String secondStart = behaviours.report();
    assertEquals(
        Set.of("started:gate:quick", "started:gate:slow"), Set.of(firstStart, secondStart));
    fixture.shutdown.request();
    fixture.advance(DRAIN);
    assertEquals("cancelled:the responder's drain timeout passed", behaviours.report());
    assertEquals(List.of(CALL), callsOf(results(fixture)), "only the first registration's attempt");
    assertTrue(behaviours.quiet());
    fixture.advance(DRAIN);
    assertEquals("cancelled:the responder's drain timeout passed", behaviours.report());
    assertEquals(List.of(CALL, CALL_TWO), callsOf(results(fixture)));
    fixture.link.serverEnds(new RpcStatus(RpcCode.OK, "", true, false));
    Background.await(ended);
  }

  private static List<String> callsOf(List<Result> results) {
    return results.stream().map(result -> result.getRef().getCallId()).toList();
  }
}
