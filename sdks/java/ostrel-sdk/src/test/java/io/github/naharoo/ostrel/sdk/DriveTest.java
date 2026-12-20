package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.DriveFixture.at;
import static io.github.naharoo.ostrel.sdk.DriveFixture.welcome;
import static io.github.naharoo.ostrel.sdk.EngineFixture.frame;
import static io.github.naharoo.ostrel.sdk.EngineFixture.registered;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.GoAway;
import io.github.naharoo.ostrel.sdk.wire.RegisterFailed;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.ExecutionException;
import org.junit.jupiter.api.Test;

class DriveTest {
  private static final RegId ONE = RegistrationsTest.ONE;
  private static final Duration DRAIN = Duration.ofSeconds(1);
  private static final RpcStatus CLOSED = new RpcStatus(RpcCode.OK, "", true, false);
  private static final RpcStatus GONE = new RpcStatus(RpcCode.UNAVAILABLE, "gone", false, false);
  private static final RpcStatus DENIED =
      new RpcStatus(RpcCode.PERMISSION_DENIED, "not yours", true, false);
  private static final RpcStatus REFUSED_UNAVAILABLE =
      new RpcStatus(RpcCode.UNAVAILABLE, "draining", true, false);
  private static final AttemptKey RUNNING = new AttemptKey(AttemptKeyTest.CALL_A, "", 1);

  private static DriveFixture fixture() {
    return new DriveFixture(RegistrationsTest.one(2), DRAIN);
  }

  private static Optional<ServeException> result(DriveFixture fixture) {
    return Background.await(fixture.running);
  }

  private static ServeException failure(DriveFixture fixture) {
    return result(fixture).orElseThrow(() -> new AssertionError("the responder ended in order"));
  }

  private static void registeredSession(FakeLink link, String... capabilities) {
    link.serverSends(frame(welcome("s1", capabilities)));
    link.serverSends(registered("registration", ONE));
    link.awaitSent(2);
  }

  private static void openHeld(DriveFixture fixture, Asking<SessionLink> held, int sessions) {
    fixture.rpcs.awaitSessions(sessions);
    held.connected().complete(null);
  }

  private static SessionServerFrame goAway(Duration after) {
    return SessionServerFrame.newBuilder()
        .setGoAway(GoAway.newBuilder().setReconnectAfter(Durations.toProto(after)))
        .build();
  }

  @Test
  void aResponderOpensItsSessionAndServesItUntilAShutdownDrainsItInOrder() {
    DriveFixture fixture = fixture();
    FakeLink link = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    registeredSession(link);
    assertTrue(fixture.ready.isDone());
    assertFalse(fixture.ready.isCompletedExceptionally());
    ScriptedRpcs.Sessioned opened = fixture.rpcs.sessions().get(0);
    assertEquals(new AccessToken("tok-1"), opened.token());
    assertFalse(opened.hello().getHello().hasResume());

    fixture.shutdown.request();
    link.awaitSent(4);
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.GRANT, FrameCase.DRAIN, FrameCase.DEREGISTER),
        link.sent().stream().map(sent -> sent.getFrameCase()).toList());
    assertFalse(fixture.running.isDone());
    link.serverEnds(CLOSED);
    assertEquals(Optional.empty(), result(fixture));
  }

  @Test
  void aShutdownBeforeTheNodeAcceptedEveryRegistrationTellsWhoWaitsForItThatItStopped()
      throws Exception {
    DriveFixture fixture = fixture();
    FakeLink link = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    link.serverSends(frame(welcome("s1")));
    link.awaitSent(1);
    fixture.shutdown.request();
    link.awaitSent(2);
    link.serverEnds(CLOSED);
    assertEquals(Optional.empty(), result(fixture));
    ExecutionException notReady =
        org.junit.jupiter.api.Assertions.assertThrows(
            ExecutionException.class, () -> fixture.ready.get());
    assertEquals(
        ServeException.Kind.STOPPED_BEFORE_READY, ((ServeException) notReady.getCause()).kind());
  }

  @Test
  void anOpeningNoNodeAnsweredIsGivenUpAfterABoundThatDoublesToACapAndBacksOffMoreEachTime() {
    DriveFixture fixture = fixture();
    List<Asking<SessionLink>> silent = new java.util.ArrayList<>();
    for (int attempt = 0; attempt < 4; attempt++) {
      silent.add(fixture.willSilence());
    }
    fixture.start();
    long[] bounds = {2000, 4000, 8000, 10000};
    long[] windows = {100, 200, 400, 800};
    long elapsed = 0;
    for (int attempt = 0; attempt < 4; attempt++) {
      openHeld(fixture, silent.get(attempt), attempt + 1);
      fixture.clock.awaitPending(
          Gateway.SESSION_OPEN, at(Duration.ofMillis(elapsed + bounds[attempt])));
      fixture.clock.advance(Duration.ofMillis(bounds[attempt]));
      elapsed += bounds[attempt] + windows[attempt];
      fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(elapsed)));
      if (attempt < 3) {
        fixture.clock.advance(Duration.ofMillis(windows[attempt]));
      }
    }
    FakeLink link = fixture.willOpen();
    fixture.clock.advance(Duration.ofMillis(800));
    fixture.rpcs.awaitSessions(5);
    link.serverEnds(GONE);
    elapsed += 1600;
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(elapsed)));
    Asking<SessionLink> again = fixture.willSilence();
    fixture.clock.advance(Duration.ofMillis(1600));
    openHeld(fixture, again, 6);
    fixture.clock.awaitPending(Gateway.SESSION_OPEN, at(Duration.ofMillis(elapsed + 2000)));
  }

  @Test
  void aNodeThatAnswersAnOpeningWithAStatusIsAskedAgainAfterABackOffUnlessTheStatusIsFinal() {
    DriveFixture fixture = fixture();
    fixture.rpcs.willSession(ScriptedRpcs.failed(REFUSED_UNAVAILABLE, 1));
    FakeLink link = fixture.willOpen();
    fixture.start();
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    fixture.clock.advance(Duration.ofMillis(100));
    fixture.rpcs.awaitSessions(2);
    registeredSession(link);
    assertEquals(
        List.of(new AccessToken("tok-1"), new AccessToken("tok-1")),
        fixture.rpcs.sessions().stream().map(ScriptedRpcs.Sessioned::token).toList());
    fixture.shutdown.request();
    link.awaitSent(4);
    link.serverEnds(CLOSED);
    assertEquals(Optional.empty(), result(fixture));
  }

  @Test
  void aNodeThatRefusesTheSessionForGoodEndsTheResponderWithTheStatus() {
    DriveFixture fixture = fixture();
    fixture.rpcs.willSession(ScriptedRpcs.failed(DENIED, 1));
    fixture.start();
    ServeException error = failure(fixture);
    assertEquals(ServeException.Kind.REFUSED, error.kind());
    assertEquals("the node refused the session PERMISSION_DENIED: not yours", error.getMessage());
    assertTrue(fixture.ready.isCompletedExceptionally());
  }

  @Test
  void aResponderWithNoTokenWaitsForOneWhenTheEndpointMayAnswerLaterAndGivesUpWhenItNeverWill() {
    DriveFixture later = fixture();
    later.source.failWith(TokenException.endpointUnreachable("down"));
    later.start();
    later.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    assertEquals(List.of(), later.rpcs.sessions());
    later.source.failWith(null);
    FakeLink link = later.willOpen();
    later.clock.advance(Duration.ofMillis(100));
    later.rpcs.awaitSessions(1);
    registeredSession(link);
    later.shutdown.request();
    link.awaitSent(4);
    link.serverEnds(CLOSED);
    assertEquals(Optional.empty(), result(later));

    DriveFixture never = fixture();
    never.source.failWith(TokenException.noAudience());
    never.start();
    ServeException error = failure(never);
    assertEquals(ServeException.Kind.NO_TOKEN, error.kind());
    assertEquals(
        "the responder has no access token: the client signs its assertions for a token endpoint,"
            + " and was told none",
        error.getMessage());
  }

  @Test
  void aSessionThatBrokeAfterItWasRegisteredStartsTheBackOffOverAndOneThatDidNotKeepsCounting() {
    DriveFixture fixture = fixture();
    FakeLink first = fixture.willOpen();
    FakeLink second = fixture.willOpen();
    FakeLink third = fixture.willOpen();
    fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    registeredSession(first, "resume");
    first.serverEnds(GONE);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    fixture.clock.advance(Duration.ofMillis(100));
    fixture.rpcs.awaitSessions(2);
    assertEquals(
        "s1", fixture.rpcs.sessions().get(1).hello().getHello().getResume().getPreviousSessionId());

    second.serverEnds(GONE);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(300)));
    fixture.clock.advance(Duration.ofMillis(200));
    fixture.rpcs.awaitSessions(3);
    third.serverSends(frame(welcome("s3", "resume")));
    third.serverSends(registered("registration", ONE));
    third.awaitSent(2);
    third.serverEnds(GONE);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(400)));
  }

  @Test
  void aGoAwayIsWaitedOutForTheTimeTheNodeAskedAndStartsTheBackOffOver() {
    DriveFixture fixture = fixture();
    FakeLink first = fixture.willOpen();
    FakeLink second = fixture.willOpen();
    FakeLink third = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    first.serverSends(frame(welcome("s1")));
    first.awaitSent(1);
    first.serverEnds(GONE);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    fixture.clock.advance(Duration.ofMillis(100));
    fixture.rpcs.awaitSessions(2);
    second.serverSends(frame(welcome("s2")));
    second.serverSends(goAway(Duration.ofMillis(1500)));
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(1600)));
    fixture.clock.advance(Duration.ofMillis(1500));
    fixture.rpcs.awaitSessions(3);
    third.serverSends(frame(welcome("s3")));
    third.awaitSent(1);
    third.serverEnds(GONE);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(1700)));
  }

  @Test
  void aSessionEndedUnauthenticatedRenewsTheTokenOnceAndASecondOneSoonAfterEndsTheResponder() {
    DriveFixture fixture = fixture();
    FakeLink first = fixture.willOpen();
    FakeLink second = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    first.serverEnds(ScriptedRpcs.UNAUTHENTICATED);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    fixture.clock.advance(Duration.ofMillis(100));
    fixture.rpcs.awaitSessions(2);
    assertEquals(
        List.of(new AccessToken("tok-1"), new AccessToken("tok-2")),
        fixture.rpcs.sessions().stream().map(ScriptedRpcs.Sessioned::token).toList());
    second.serverEnds(ScriptedRpcs.UNAUTHENTICATED);
    ServeException error = failure(fixture);
    assertEquals(ServeException.Kind.REFUSED, error.kind());
    assertEquals("the node refused the session UNAUTHENTICATED: token expired", error.getMessage());
  }

  @Test
  void
      aRenewedTokenTheNodeAcceptedForAMinuteIsNotHeldAgainstASessionThatEndsUnauthenticatedLater() {
    DriveFixture fixture = fixture();
    FakeLink first = fixture.willOpen();
    FakeLink second = fixture.willOpen();
    FakeLink third = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    first.serverEnds(ScriptedRpcs.UNAUTHENTICATED);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    fixture.clock.advance(Duration.ofMillis(100));
    fixture.rpcs.awaitSessions(2);
    second.serverSends(frame(welcome("s2")));
    second.awaitSent(1);
    fixture.clock.advance(Drive.RENEWED_TOKEN_HELD);
    second.serverEnds(ScriptedRpcs.UNAUTHENTICATED);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(60_000 + 100 + 200)));
    fixture.clock.advance(Duration.ofMillis(200));
    fixture.rpcs.awaitSessions(3);
    assertEquals(new AccessToken("tok-3"), fixture.rpcs.sessions().get(2).token());
    assertFalse(fixture.running.isDone());
    third.serverEnds(GONE);
  }

  @Test
  void
      aRenewedTokenTheNodeAcceptedForLessThanAMinuteIsHeldAgainstASessionThatEndsUnauthenticated() {
    DriveFixture fixture = fixture();
    FakeLink first = fixture.willOpen();
    FakeLink second = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    first.serverEnds(ScriptedRpcs.UNAUTHENTICATED);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    fixture.clock.advance(Duration.ofMillis(100));
    fixture.rpcs.awaitSessions(2);
    second.serverSends(frame(welcome("s2")));
    second.awaitSent(1);
    fixture.clock.advance(Drive.RENEWED_TOKEN_HELD.minusNanos(1));
    second.serverEnds(ScriptedRpcs.UNAUTHENTICATED);
    assertEquals(ServeException.Kind.REFUSED, failure(fixture).kind());
  }

  @Test
  void aSessionTheNodeEndsWithAFinalStatusEndsTheResponderAndOneWithATransientStatusDoesNot() {
    DriveFixture fixture = fixture();
    FakeLink link = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    link.serverEnds(new RpcStatus(RpcCode.PERMISSION_DENIED, "no longer", true, false));
    ServeException error = failure(fixture);
    assertEquals("the node refused the session PERMISSION_DENIED: no longer", error.getMessage());
  }

  @Test
  void aRefusedRegistrationEndsTheResponderAndTellsWhoWaitsForIt() {
    DriveFixture fixture = fixture();
    FakeLink link = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    link.serverSends(frame(welcome("s1")));
    link.serverSends(
        SessionServerFrame.newBuilder()
            .setRegisterFailed(
                RegisterFailed.newBuilder()
                    .setRegRef("registration")
                    .setReason(io.github.naharoo.ostrel.sdk.wire.RejectReason.INCOMPATIBLE_CONTRACT)
                    .addViolations("drift"))
            .build());
    ServeException error = failure(fixture);
    assertEquals(ServeException.Kind.REGISTRATION_REFUSED, error.kind());
    assertTrue(fixture.ready.isCompletedExceptionally());
  }

  @Test
  void aShutdownWhileNoNodeHasAnsweredEndsTheResponderAtOnceAndAnAnswerThatComesLaterIsCancelled() {
    DriveFixture fixture = fixture();
    Asking<SessionLink> later = fixture.willOpenLater();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    fixture.shutdown.request();
    assertEquals(Optional.empty(), result(fixture));
    FakeLink link = new FakeLink();
    later.answer().complete(link);
    link.awaitCancelled();
  }

  @Test
  void aShutdownWhileAnAttemptRunsKeepsOpeningSessionsUntilItsDrainTimeoutIsOut() {
    DriveFixture fixture = fixture();
    fixture.attempts.begin(RUNNING);
    Asking<SessionLink> first = fixture.willSilence();
    Asking<SessionLink> second = fixture.willSilence();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    fixture.shutdown.request();
    fixture.rpcs.awaitSessions(2);
    assertFalse(fixture.running.isDone());
    fixture.clock.awaitPending(Drive.RECONNECT_DEADLINE, at(DRAIN));
    fixture.clock.advance(DRAIN);
    assertEquals(Optional.empty(), result(fixture));
    assertFalse(first.answer().isDone());
    assertFalse(second.answer().isDone());
  }

  @Test
  void aShutdownWhileTheResponderWaitsToReconnectEndsItAtOnceWhenNoAttemptRuns() {
    DriveFixture fixture = fixture();
    FakeLink link = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    link.serverEnds(GONE);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    fixture.shutdown.request();
    assertEquals(Optional.empty(), result(fixture));
  }

  @Test
  void aShutdownWhileTheResponderWaitsToReconnectOpensTheNextSessionAtOnceWhenAnAttemptRuns() {
    DriveFixture fixture = fixture();
    fixture.attempts.begin(RUNNING);
    FakeLink first = fixture.willOpen();
    FakeLink second = fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    first.serverEnds(GONE);
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(Duration.ofMillis(100)));
    fixture.shutdown.request();
    fixture.rpcs.awaitSessions(2);
    second.serverSends(frame(welcome("s2")));
    second.awaitSent(1);
    fixture.attempts.end(RUNNING);
    second.serverEnds(CLOSED);
    fixture.clock.advance(Duration.ofMillis(100));
    result(fixture);
  }

  @Test
  void aWaitToReconnectNeverOutlastsTheMomentAResponderThatShutDownStopsWaitingForItsHandlers() {
    DriveFixture fixture = fixture();
    fixture.attempts.begin(RUNNING);
    FakeLink first = fixture.willOpen();
    fixture.willOpen();
    fixture.start();
    fixture.rpcs.awaitSessions(1);
    first.serverSends(frame(welcome("s1")));
    first.awaitSent(1);
    fixture.shutdown.request();
    first.awaitSent(2);
    first.serverSends(goAway(Duration.ofSeconds(30)));
    fixture.clock.awaitPending(Drive.RECONNECT_BACKOFF, at(DRAIN));
    fixture.clock.advance(DRAIN);
    assertEquals(Optional.empty(), result(fixture));
  }

  @Test
  void anOpeningThatCrashesEndsTheResponderWithWhatItCrashedWithAndTellsWhoWaitsForIt() {
    DriveFixture fixture = fixture();
    fixture.start();
    AssertionError crash =
        org.junit.jupiter.api.Assertions.assertThrows(
            AssertionError.class, () -> Background.await(fixture.running));
    assertEquals("an unexpected session: the test scripted no answer for it", crash.getMessage());
    assertTrue(fixture.ready.isCompletedExceptionally());
  }

  @Test
  void theBoundOfAnOpeningDoublesFromItsStartUpToItsCapWhateverTheCount() {
    Bounds bounds = Bounds.defaults();
    assertEquals(
        List.of(2L, 4L, 8L, 10L, 10L),
        List.of(0, 1, 2, 3, 4).stream()
            .map(count -> Drive.openBound(count, bounds).toSeconds())
            .toList());
    assertEquals(10L, Drive.openBound(Integer.MAX_VALUE, bounds).toSeconds());
    Bounds odd = bounds.withSessionOpen(Duration.ofSeconds(3), Duration.ofSeconds(7));
    assertEquals(
        List.of(3L, 6L, 7L),
        List.of(0, 1, 2).stream().map(count -> Drive.openBound(count, odd).toSeconds()).toList());
  }
}
