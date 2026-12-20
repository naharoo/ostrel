package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.EngineFixture.BEAT;
import static io.github.naharoo.ostrel.sdk.EngineFixture.LEASE;
import static io.github.naharoo.ostrel.sdk.EngineFixture.at;
import static io.github.naharoo.ostrel.sdk.EngineFixture.frame;
import static io.github.naharoo.ostrel.sdk.EngineFixture.registered;
import static io.github.naharoo.ostrel.sdk.EngineFixture.welcome;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.AttemptHeartbeat;
import io.github.naharoo.ostrel.sdk.wire.GoAway;
import io.github.naharoo.ostrel.sdk.wire.HeartbeatAck;
import io.github.naharoo.ostrel.sdk.wire.RegState;
import io.github.naharoo.ostrel.sdk.wire.RegisterFailed;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class EngineTest {
  private static final Duration LONG = Duration.ofSeconds(30);
  private static final RpcStatus GONE =
      new RpcStatus(RpcCode.UNAVAILABLE, "node gone", false, false);
  private static final RegId ONE = RegistrationsTest.ONE;
  private static final RegId TWO = RegistrationsTest.TWO;

  private static EngineFixture one() {
    return new EngineFixture(RegistrationsTest.one(2), LONG);
  }

  private static EngineFixture two() {
    return new EngineFixture(RegistrationsTest.two(), LONG);
  }

  private static SessionServerFrame ack() {
    return SessionServerFrame.newBuilder()
        .setHeartbeatAck(HeartbeatAck.getDefaultInstance())
        .build();
  }

  private static Ended end(EngineFixture fixture, CompletableFuture<Ended> ended) {
    fixture.link.serverEnds(GONE);
    return Background.await(ended);
  }

  private static ServeException failure(Ended ended) {
    return assertInstanceOf(Ended.Failed.class, ended).error();
  }

  @Test
  void theNodeIsAskedForEveryRegistrationInTheOrderTheyWereDeclaredOnceItWelcomes() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> ended = fixture.serve(false);
    assertEquals(List.of(), fixture.sent());
    assertEquals(List.of(at(2)), fixture.clock.pending(Engine.SESSION_WELCOME));

    fixture.serverSends(frame(welcome("s1")));
    assertEquals(
        List.of("registration", "registration-1"),
        fixture.sent().stream().map(sent -> sent.getRegister().getRegRef()).toList());
    assertEquals(List.of(), fixture.clock.pending(Engine.SESSION_WELCOME));
    assertEquals(
        new Ended.Broken(new Break.Rpc(RpcCode.UNAVAILABLE, "node gone")), end(fixture, ended));
    assertTrue(fixture.link.cancelled());
  }

  @Test
  void aNodeThatAnswersTheSessionAndNeverWelcomesIsLeftAfterTheBoundAndSaysSo() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.advance(EngineFixture.WELCOME_BOUND.minusNanos(1));
    assertFalse(ended.isDone());
    fixture.advance(Duration.ofNanos(1));
    Ended result = Background.await(ended);
    assertEquals(new Ended.Broken(new Break.NoWelcome(EngineFixture.WELCOME_BOUND)), result);
    assertEquals(
        "the node answered the Session and sent no Welcome within 2s",
        ((Ended.Broken) result).reason().describe());
    assertTrue(fixture.link.cancelled());
    assertEquals(List.of(), fixture.sent());
  }

  @Test
  void theRegistrationsAreHeldOnceEveryOneIsConfirmedAndOnlyThenAreCreditsGranted() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1")));
    fixture.serverSends(registered("registration", ONE));
    assertFalse(fixture.ready.isDone());
    assertEquals(List.of(FrameCase.REGISTER, FrameCase.REGISTER), fixture.sentKinds());
    assertFalse(fixture.engine.wasRegistered());

    fixture.serverSends(registered("registration-1", TWO));
    assertTrue(fixture.ready.isDone());
    assertFalse(fixture.ready.isCompletedExceptionally());
    assertTrue(fixture.engine.wasRegistered());
    List<SessionClientFrame> sent = fixture.sent();
    assertEquals(4, sent.size());
    assertEquals(ONE.value(), sent.get(2).getGrant().getRegId());
    assertEquals(2, sent.get(2).getGrant().getN());
    assertEquals(TWO.value(), sent.get(3).getGrant().getRegId());
    assertEquals(3, sent.get(3).getGrant().getN());
    end(fixture, ended);
  }

  @Test
  void theResponderIsReadyOnlyOnceTheCreditsOfEveryRegistrationAreWritten() {
    EngineFixture fixture = two();
    java.util.concurrent.atomic.AtomicInteger writtenWhenReady =
        new java.util.concurrent.atomic.AtomicInteger(-1);
    CompletableFuture<Void> noted =
        fixture.ready.thenRun(() -> writtenWhenReady.set(fixture.sent().size()));
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE, TWO);
    Background.await(noted);
    assertEquals(4, writtenWhenReady.get());
    end(fixture, ended);
  }

  @Test
  void aRegisteredForARegistrationNeverAskedForChangesNothing() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1")));
    fixture.serverSends(registered("elsewhere", ONE));
    assertFalse(fixture.ready.isDone());
    assertFalse(ended.isDone());
    end(fixture, ended);
  }

  @Test
  void aNodeThatNeverRegistersEveryRegistrationIsLeftAfterTheLeaseTtlAndNamesTheGroupsMissing() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1")));
    assertEquals(List.of(at(LEASE)), fixture.clock.pending(Engine.SESSION_REGISTERED));
    fixture.serverSends(registered("registration", ONE));
    fixture.advance(LEASE.minusNanos(1));
    assertFalse(ended.isDone());
    fixture.advance(Duration.ofNanos(1));
    Ended result = Background.await(ended);
    assertEquals(new Ended.Broken(new Break.NoRegistered("the group g2", LEASE)), result);
    assertEquals(
        "the node sent no Registered for the group g2 within the lease ttl of 20s",
        ((Ended.Broken) result).reason().describe());
  }

  @Test
  void theGroupsOfSeveralMissingRegistrationsAreAllNamed() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1")));
    fixture.advance(BEAT);
    fixture.advance(BEAT);
    fixture.serverSends(ack());
    fixture.advance(LEASE.minus(BEAT.multipliedBy(2)));
    assertEquals(
        new Ended.Broken(new Break.NoRegistered("the groups g1, g2", LEASE)),
        Background.await(ended));
  }

  @Test
  void whenEveryRegistrationIsConfirmedNoRegisteredIsWaitedForAnyLonger() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE, TWO);
    assertEquals(List.of(), fixture.clock.pending(Engine.SESSION_REGISTERED));
    end(fixture, ended);
  }

  @Test
  void aRefusedRegistrationEndsTheResponderWithTheReasonAndTheViolations() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1")));
    fixture.serverSends(refusal("registration"));
    ServeException error = failure(Background.await(ended));
    assertEquals(ServeException.Kind.REGISTRATION_REFUSED, error.kind());
    assertEquals(
        "the node refused the registration INCOMPATIBLE_CONTRACT: drift, more", error.getMessage());
    assertEquals(Optional.of(RejectReason.INCOMPATIBLE_CONTRACT), error.rejectReason());
    assertEquals(List.of("drift", "more"), error.violations());
  }

  private static SessionServerFrame refusal(String regRef) {
    return SessionServerFrame.newBuilder()
        .setRegisterFailed(
            RegisterFailed.newBuilder()
                .setRegRef(regRef)
                .setReason(io.github.naharoo.ostrel.sdk.wire.RejectReason.INCOMPATIBLE_CONTRACT)
                .addViolations("drift")
                .addViolations("more"))
        .build();
  }

  @Test
  void aRefusedRegistrationOfSeveralNamesItAndGivesUpTheOnesTheNodeAccepted() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1")));
    fixture.serverSends(registered("registration", ONE));
    fixture.serverSends(refusal("registration-1"));
    ServeException error = failure(Background.await(ended));
    assertEquals(ServeException.Kind.ONE_REGISTRATION_REFUSED, error.kind());
    assertEquals(
        "the node refused the registration of `b.v1` in the group `g2` INCOMPATIBLE_CONTRACT:"
            + " drift, more",
        error.getMessage());
    SessionClientFrame last = fixture.sent().get(fixture.sent().size() - 1);
    assertEquals(ONE.value(), last.getDeregister().getRegId());
    assertEquals(3, fixture.sent().size());
  }

  @Test
  void aHeartbeatIsWrittenEveryIntervalAndNotBefore() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    assertEquals(List.of(FrameCase.REGISTER, FrameCase.GRANT), fixture.sentKinds());
    assertEquals(List.of(at(BEAT)), fixture.clock.pending(Engine.SESSION_HEARTBEAT));

    fixture.advance(BEAT.minusNanos(1));
    assertEquals(List.of(FrameCase.REGISTER, FrameCase.GRANT), fixture.sentKinds());
    fixture.advance(Duration.ofNanos(1));
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.GRANT, FrameCase.HEARTBEAT), fixture.sentKinds());
    fixture.serverSends(ack());
    fixture.advance(BEAT);
    assertEquals(
        3,
        fixture.sentKinds().stream()
            .filter(kind -> kind == FrameCase.HEARTBEAT || kind == FrameCase.REGISTER)
            .count());
    assertEquals(FrameCase.HEARTBEAT, fixture.sent().get(3).getFrameCase());
    end(fixture, ended);
  }

  @Test
  void aHeartbeatListsTheAttemptsInFlightByCallBranchAndNumber() {
    EngineFixture fixture = one();
    fixture.attempts.begin(new AttemptKey(AttemptKeyTest.CALL_B, "", 1));
    fixture.attempts.begin(new AttemptKey(AttemptKeyTest.CALL_A, "", 10));
    fixture.attempts.begin(new AttemptKey(AttemptKeyTest.CALL_A, "", 9));
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    fixture.advance(BEAT);
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.GRANT, FrameCase.HEARTBEAT), fixture.sentKinds());
    SessionClientFrame beat = fixture.sent().get(fixture.sent().size() - 1);
    assertEquals(
        List.of(
            new AttemptKey(AttemptKeyTest.CALL_A, "", 9).toWire(),
            new AttemptKey(AttemptKeyTest.CALL_A, "", 10).toWire(),
            new AttemptKey(AttemptKeyTest.CALL_B, "", 1).toWire()),
        beat.getHeartbeat().getInFlightList().stream().map(AttemptHeartbeat::getRef).toList());
    end(fixture, ended);
  }

  @Test
  void aNodeThatSendsNothingForTheLeaseTtlIsGoneAndAFrameStartsTheCountAgain() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    fixture.advance(BEAT);
    fixture.advance(BEAT);
    fixture.serverSends(ack());
    fixture.advance(BEAT);
    fixture.advance(BEAT);
    assertFalse(ended.isDone());
    fixture.advance(BEAT);
    Ended result = Background.await(ended);
    assertEquals(new Ended.Broken(new Break.Silent(Duration.ofSeconds(21))), result);
    assertEquals(
        "the node sent no frame for 21s, so it is gone",
        ((Ended.Broken) result).reason().describe());
  }

  @Test
  void aNodeSilentForExactlyTheLeaseTtlIsGone() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(
        welcome("s1").setLeaseTtl(Durations.toProto(Duration.ofSeconds(14))), ONE);
    fixture.advance(BEAT);
    assertFalse(ended.isDone());
    fixture.advance(BEAT);
    assertEquals(
        new Ended.Broken(new Break.Silent(Duration.ofSeconds(14))), Background.await(ended));
  }

  @Test
  void aTokenTheClientRenewedIsToldToTheNodeOnceAndATokenItAlreadyHasIsNot() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    renewing(fixture, BEAT);
    assertEquals(0, count(fixture, FrameCase.REAUTH));

    fixture.token.set(new AccessToken("t2"));
    renewing(fixture, BEAT);
    assertEquals(1, count(fixture, FrameCase.REAUTH));
    SessionClientFrame reauth =
        fixture.sent().stream().filter(sent -> sent.hasReauth()).findFirst().orElseThrow();
    assertEquals("t2", reauth.getReauth().getAccessToken());

    renewing(fixture, BEAT);
    assertEquals(1, count(fixture, FrameCase.REAUTH));
    end(fixture, ended);
  }

  @Test
  void aSessionWhoseClientCannotRenewItsTokenGoesOnServing() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    fixture.token.set(TokenException.noAudience());
    renewing(fixture, BEAT);
    assertEquals(0, count(fixture, FrameCase.REAUTH));
    assertEquals(1, count(fixture, FrameCase.HEARTBEAT));
    assertFalse(ended.isDone());
    fixture.token.set(new AccessToken("t3"));
    renewing(fixture, BEAT);
    assertEquals(1, count(fixture, FrameCase.REAUTH));
    end(fixture, ended);
  }

  private static void renewing(EngineFixture fixture, Duration span) {
    long before = fixture.mailbox.postedCount();
    fixture.clock.advance(span);
    fixture.awaitPosted(before + 2);
    fixture.serverSends(ack());
  }

  private static long count(EngineFixture fixture, FrameCase kind) {
    return fixture.sentKinds().stream().filter(sent -> sent == kind).count();
  }

  @Test
  void aFirstFrameThatIsNoWelcomeAndASecondWelcomeAreViolationsThatEndTheResponder() {
    EngineFixture first = one();
    CompletableFuture<Ended> notWelcome = first.serve(false);
    first.serverSends(registered("registration", ONE));
    ServeException early = failure(Background.await(notWelcome));
    assertEquals(ServeException.Kind.VIOLATED, early.kind());
    assertEquals(
        SessionViolation.Kind.FIRST_FRAME_NOT_WELCOME,
        ((SessionViolation) early.getCause()).kind());

    EngineFixture second = one();
    CompletableFuture<Ended> twice = second.serve(false);
    second.serverSends(frame(welcome("s1")));
    second.serverSends(frame(welcome("s2")));
    ServeException late = failure(Background.await(twice));
    assertEquals(
        "the node broke the session protocol: the node welcomed the session twice",
        late.getMessage());
    assertEquals(SessionViolation.Kind.WELCOME_TWICE, ((SessionViolation) late.getCause()).kind());
  }

  @Test
  void aFrameOfTheInvocationHalfIsAViolationUntilThatHalfIsServed() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    fixture.serverSends(
        SessionServerFrame.newBuilder()
            .setInvocation(io.github.naharoo.ostrel.sdk.wire.Invocation.getDefaultInstance())
            .build());
    assertEquals(
        SessionViolation.Kind.UNEXPECTED_FRAME,
        ((SessionViolation) failure(Background.await(ended)).getCause()).kind());
  }

  @Test
  void aStreamThatEndsIsABreakWithTheStatusItEndedWithOrAClosedOneWhenItEndedWithNone() {
    EngineFixture status = one();
    CompletableFuture<Ended> withStatus = status.serve(false);
    status.link.serverEnds(new RpcStatus(RpcCode.UNAVAILABLE, "going away", true, false));
    assertEquals(
        new Ended.Broken(new Break.Rpc(RpcCode.UNAVAILABLE, "going away")),
        Background.await(withStatus));
    assertEquals(
        "the node ended the session UNAVAILABLE: going away",
        new Break.Rpc(RpcCode.UNAVAILABLE, "going away").describe());

    EngineFixture closed = one();
    CompletableFuture<Ended> plain = closed.serve(false);
    closed.serverSends(frame(welcome("s1")));
    closed.link.serverEnds(new RpcStatus(RpcCode.OK, "", true, false));
    assertEquals(new Ended.Broken(new Break.Closed()), Background.await(plain));
    assertEquals("the node closed the session", new Break.Closed().describe());
  }

  @Test
  void aGoAwayEndsTheSessionWithHowLongTheNodeAsksToWait() {
    EngineFixture timed = one();
    CompletableFuture<Ended> withWait = timed.serve(false);
    timed.welcomeAndRegister(welcome("s1"), ONE);
    timed.serverSends(
        SessionServerFrame.newBuilder()
            .setGoAway(
                GoAway.newBuilder().setReconnectAfter(Durations.toProto(Duration.ofMillis(1500))))
            .build());
    assertEquals(new Ended.GoAway(Duration.ofMillis(1500)), Background.await(withWait));

    EngineFixture bare = one();
    CompletableFuture<Ended> noWait = bare.serve(false);
    bare.welcomeAndRegister(welcome("s1"), ONE);
    bare.serverSends(
        SessionServerFrame.newBuilder().setGoAway(GoAway.getDefaultInstance()).build());
    assertEquals(new Ended.GoAway(Duration.ZERO), Background.await(noWait));
  }

  @Test
  void aHeartbeatAckThatSaysAHeldRegistrationIsNoLongerLiveBreaksTheSession() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    fixture.serverSends(
        SessionServerFrame.newBuilder()
            .setHeartbeatAck(
                HeartbeatAck.newBuilder()
                    .addRegistrations(RegState.newBuilder().setRegId(TWO.value()).setLive(false)))
            .build());
    assertFalse(ended.isDone());
    fixture.serverSends(
        SessionServerFrame.newBuilder()
            .setHeartbeatAck(
                HeartbeatAck.newBuilder()
                    .addRegistrations(RegState.newBuilder().setRegId(ONE.value()).setLive(false)))
            .build());
    Ended result = Background.await(ended);
    assertEquals(new Ended.Broken(new Break.RegistrationLost()), result);
    assertEquals(
        "the node no longer holds the registration", ((Ended.Broken) result).reason().describe());
  }

  @Test
  void anAttemptTheNodeSaysIsGoneIsForgottenWhetherTheWelcomeOrAHeartbeatAckSaysSo() {
    AttemptKey welcomed = new AttemptKey(AttemptKeyTest.CALL_A, "", 1);
    AttemptKey acked = new AttemptKey(AttemptKeyTest.CALL_B, "", 1);
    EngineFixture fixture = one();
    fixture.attempts.begin(welcomed);
    fixture.attempts.begin(acked);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1").addGone(welcomed.toWire())));
    assertEquals(List.of(acked), fixture.attempts.inFlight());
    fixture.serverSends(
        SessionServerFrame.newBuilder()
            .setHeartbeatAck(
                HeartbeatAck.newBuilder()
                    .addAttempts(
                        io.github.naharoo.ostrel.sdk.wire.AttemptState.newBuilder()
                            .setRef(acked.toWire())
                            .setState(io.github.naharoo.ostrel.sdk.wire.AttemptState.State.GONE)))
            .build());
    assertTrue(fixture.attempts.isEmpty());
    end(fixture, ended);
  }

  @Test
  void whatAnEarlierSessionLeftInTheMailboxIsNotTakenForTheFramesOfThisOne() {
    EngineFixture fixture = one();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    fixture.mailbox.post(new Event.Frame(new Object(), new StreamEvent.End<>(GONE)));
    fixture.quiet();
    assertFalse(ended.isDone());
    end(fixture, ended);
  }

  @Test
  void aResponderThatEndsBeforeItIsReadyTellsWhoWaitsForItWhyOrThatItStopped() {
    EngineFixture refused = one();
    ServeException error = ServeException.refused(RpcCode.PERMISSION_DENIED, "no");
    refused.engine.notReady(Optional.of(error));
    assertTrue(refused.ready.isCompletedExceptionally());
    assertEquals(
        error,
        org.junit.jupiter.api.Assertions.assertThrows(
                java.util.concurrent.ExecutionException.class, refused.ready::get)
            .getCause());

    EngineFixture stopped = one();
    stopped.engine.notReady(Optional.empty());
    assertEquals(
        ServeException.Kind.STOPPED_BEFORE_READY,
        ((ServeException)
                org.junit.jupiter.api.Assertions.assertThrows(
                        java.util.concurrent.ExecutionException.class, stopped.ready::get)
                    .getCause())
            .kind());
  }
}
