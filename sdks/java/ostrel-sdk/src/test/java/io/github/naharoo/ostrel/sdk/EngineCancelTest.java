package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.EngineFixture.BEAT;
import static io.github.naharoo.ostrel.sdk.EngineFixture.welcome;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.AttemptState;
import io.github.naharoo.ostrel.sdk.wire.Result;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class EngineCancelTest extends CallingTest {
  @Test
  void aCancelStopsTheHandlerWithTheReasonAndItsResultIsACancelAcknowledgement() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "cancel")));
    assertEquals("started:cancel", behaviours.report());
    fixture.serverSends(Invoking.cancel(CALL, 1, "no longer wanted"));
    assertEquals("cancelled:the call was cancelled: no longer wanted", behaviours.report());
    fixture.link.awaitSent(3);
    assertEquals(Result.ResultCase.CANCELLED, results(fixture).get(0).getResultCase());
    end(fixture, ended);
  }

  @Test
  void aCancelOfAnAttemptTheResponderDoesNotHoldChangesNothing() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    int before = fixture.sent().size();
    fixture.serverSends(Invoking.cancel(CALL, 9, "x"));
    assertEquals(before, fixture.sent().size());
    assertFalse(ended.isDone(), "the Session goes on");
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "served")));
    fixture.link.awaitSent(before + 1);
    assertEquals("served", results(fixture).get(0).getPayload().toStringUtf8());
    end(fixture, ended);
  }

  @Test
  void aHeartbeatAckThatAsksForACancelStopsTheHandlerAsRequested() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "cancel")));
    assertEquals("started:cancel", behaviours.report());
    fixture.serverSends(Invoking.attemptIs(CALL, 1, AttemptState.State.CANCEL_REQUESTED, "why"));
    assertEquals("cancelled:the call was cancelled: why", behaviours.report());
    fixture.link.awaitSent(3);
    assertEquals(Result.ResultCase.CANCELLED, results(fixture).get(0).getResultCase());
    end(fixture, ended);
  }

  @Test
  void aHeartbeatAckThatSaysGoneStopsTheHandlerDropsItsResultAndFreesItsCreditAtOnce() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "cancel")));
    assertEquals("started:cancel", behaviours.report());
    fixture.serverSends(Invoking.attemptIs(CALL, 1, AttemptState.State.GONE, ""));
    assertEquals("cancelled:the attempt has ended on the node", behaviours.report());
    assertEquals(List.of(2, 1), grants(fixture));
    assertTrue(fixture.attempts.isEmpty());
    fixture.advance(BEAT);
    assertEquals(List.of(), results(fixture), "a result of an attempt that is gone is never sent");
    end(fixture, ended);
  }

  @Test
  void aDeadlineOnlyTheResponderNoticedHoldsTheCancelUntilTheNodeAsksOrSaysGone() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            invoke(CALL, 1, "cancel").setTimeLeft(Frames.duration(Duration.ofSeconds(5)))));
    assertEquals("started:cancel", behaviours.report());
    assertEquals(
        List.of(fixture.time.now().plus(Duration.ofSeconds(5))),
        fixture.clock.pending(Attempts.HANDLER_DEADLINE));
    fixture.advance(Duration.ofSeconds(5).minusNanos(1));
    assertTrue(behaviours.quiet());
    long posted = fixture.mailbox.postedCount();
    fixture.advance(Duration.ofNanos(1));
    assertEquals("cancelled:the attempt's deadline passed", behaviours.report());
    fixture.awaitPosted(posted + 1);
    fixture.quiet();
    fixture.advance(BEAT);
    assertEquals(List.of(), results(fixture), "the held cancel is not sent");
    SessionClientFrame beat = fixture.sent().get(fixture.sent().size() - 1);
    assertEquals(FrameCase.HEARTBEAT, beat.getFrameCase());
    assertEquals(CALL, beat.getHeartbeat().getInFlight(0).getRef().getCallId());
    fixture.serverSends(Invoking.cancel(CALL, 1, "now"));
    assertEquals(Result.ResultCase.CANCELLED, results(fixture).get(0).getResultCase());
    end(fixture, ended);
  }

  @Test
  void aCancelTheNodeAskedForWhileTheHandlerRunsOnAfterTheDeadlineStopIsAnsweredWhenItEnds() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            invoke(CALL, 1, "stubborn:g").setTimeLeft(Frames.duration(Duration.ofSeconds(5)))));
    assertEquals("started:stubborn:g", behaviours.report());
    fixture.advance(Duration.ofSeconds(5));
    assertEquals("cancelled:the attempt's deadline passed", behaviours.report());
    fixture.serverSends(Invoking.cancel(CALL, 1, "now"));
    assertEquals(List.of(), results(fixture), "the handler has not returned yet");
    behaviours.release("g");
    fixture.link.awaitSent(3);
    assertEquals(Result.ResultCase.CANCELLED, results(fixture).get(0).getResultCase());
    end(fixture, ended);
  }

  @Test
  void aHeldCancelIsDroppedWhenTheNodeSaysTheAttemptIsGone() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            invoke(CALL, 1, "cancel").setTimeLeft(Frames.duration(Duration.ofSeconds(5)))));
    assertEquals("started:cancel", behaviours.report());
    long posted = fixture.mailbox.postedCount();
    fixture.advance(Duration.ofSeconds(5));
    assertEquals("cancelled:the attempt's deadline passed", behaviours.report());
    fixture.awaitPosted(posted + 1);
    fixture.quiet();
    fixture.serverSends(Invoking.attemptIs(CALL, 1, AttemptState.State.GONE, ""));
    assertTrue(fixture.attempts.isEmpty());
    assertEquals(List.of(), results(fixture));
    end(fixture, ended);
  }

  @Test
  void
      aCancelTheNodeAskedForBeforeTheDeadlineReleasesNothingForTheDeadlineButIsAnsweredAsRequested() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            invoke(CALL, 1, "cancel").setTimeLeft(Frames.duration(Duration.ofSeconds(5)))));
    assertEquals("started:cancel", behaviours.report());
    fixture.serverSends(Invoking.cancel(CALL, 1, "first"));
    assertEquals("cancelled:the call was cancelled: first", behaviours.report());
    fixture.link.awaitSent(3);
    assertEquals(Result.ResultCase.CANCELLED, results(fixture).get(0).getResultCase());
    assertEquals(
        List.of(),
        fixture.clock.pending(Attempts.HANDLER_DEADLINE),
        "the deadline timer went with the handler");
    end(fixture, ended);
  }

  @Test
  void anInvocationThatNamesNoTimeLeftIsNeverStoppedForItsDeadlineWhileOneThatNamesOneIs() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(
        welcome("s1")
            .setLeaseTtl(Frames.duration(Duration.ofHours(3)))
            .setHeartbeatInterval(Frames.duration(Duration.ofHours(1))),
        ONE);
    Moment start = fixture.time.now();
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:g")));
    assertEquals("started:gate:g", behaviours.report());
    List<Moment> theOnlyDeadline = List.of(start.plus(Duration.ofSeconds(30)));
    assertEquals(theOnlyDeadline, fixture.clock.pending(Attempts.HANDLER_DEADLINE));
    fixture.serverSends(Invoking.frame(invoke(CALL, 2, "gate:h").clearTimeLeft()));
    assertEquals("started:gate:h", behaviours.report());
    assertEquals(
        theOnlyDeadline,
        fixture.clock.pending(Attempts.HANDLER_DEADLINE),
        "no timer was set for the attempt that named no time left");
    fixture.advance(Duration.ofHours(1));
    assertEquals("cancelled:the attempt's deadline passed", behaviours.report());
    behaviours.release("h");
    fixture.link.awaitSent(4);
    assertEquals(1, results(fixture).size());
    assertEquals("released:h", results(fixture).get(0).getPayload().toStringUtf8());
    assertEquals(2, results(fixture).get(0).getRef().getAttempt());
    end(fixture, ended);
  }

  @Test
  void anInvocationWithNoTimeLeftAtAllStopsItsHandlerForItsDeadlineAtOnce() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(invoke(CALL, 1, "cancel").setTimeLeft(Frames.duration(Duration.ZERO))));
    assertEquals("started:cancel", behaviours.report());
    assertEquals("cancelled:the attempt's deadline passed", behaviours.report());
    assertEquals(List.of(), fixture.clock.pending(Attempts.HANDLER_DEADLINE));
    end(fixture, ended);
  }

  @Test
  void anAttemptTheWelcomeListsAsGoneStopsItsHandlerAndItsResultIsNeverSent() {
    EngineFixture fixture = fixture(2);
    CompletableFuture<Ended> first = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "cancel")));
    assertEquals("started:cancel", behaviours.report());
    end(fixture, first);
    fixture.reconnect();
    CompletableFuture<Ended> second = fixture.serve(true);
    fixture.serverSends(EngineFixture.frame(welcome("s2").addGone(EngineFixture.ref(CALL, 1))));
    assertEquals("cancelled:the attempt has ended on the node", behaviours.report());
    assertTrue(fixture.attempts.isEmpty());
    fixture.serverSends(EngineFixture.registered("registration", ONE));
    assertEquals(List.of(), results(fixture));
    end(fixture, second);
  }
}
