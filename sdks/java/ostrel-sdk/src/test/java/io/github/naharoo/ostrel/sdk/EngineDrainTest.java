package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.EngineFixture.at;
import static io.github.naharoo.ostrel.sdk.EngineFixture.frame;
import static io.github.naharoo.ostrel.sdk.EngineFixture.welcome;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.Registrations.Declared;
import io.github.naharoo.ostrel.sdk.wire.Drained;
import io.github.naharoo.ostrel.sdk.wire.HeartbeatAck;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class EngineDrainTest {
  private static final RegId ONE = RegistrationsTest.ONE;
  private static final RegId TWO = RegistrationsTest.TWO;
  private static final Duration DRAIN = Duration.ofSeconds(5);
  private static final RpcStatus CLOSED = new RpcStatus(RpcCode.OK, "", true, false);
  private static final AttemptKey RUNNING = new AttemptKey(AttemptKeyTest.CALL_A, "", 1);

  private static EngineFixture one(Duration drainTimeout) {
    Draft draft = RegistrationTest.draft("g1", 2);
    draft.drainTimeout = drainTimeout;
    return new EngineFixture(
        Registrations.of(List.of(new Declared(draft, RegistrationTest.handlers("a.v1.S/M")))),
        drainTimeout);
  }

  private static SessionServerFrame drained() {
    return SessionServerFrame.newBuilder().setDrained(Drained.getDefaultInstance()).build();
  }

  private static SessionServerFrame ack() {
    return SessionServerFrame.newBuilder()
        .setHeartbeatAck(HeartbeatAck.getDefaultInstance())
        .build();
  }

  @Test
  void aShutdownIsWrittenAsADrainAndAnAckingNodeIsWaitedForBeforeTheRegistrationsAreGivenUp() {
    EngineFixture fixture = one(DRAIN);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE);
    fixture.shutdown.request();
    fixture.quiet();
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.GRANT, FrameCase.DRAIN), fixture.sentKinds());
    assertEquals(List.of(at(DRAIN)), fixture.clock.pending(Engine.SESSION_DRAIN));
    assertFalse(ended.isDone());

    fixture.serverSends(drained());
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.GRANT, FrameCase.DRAIN, FrameCase.DEREGISTER),
        fixture.sentKinds());
    assertEquals(ONE.value(), fixture.sent().get(3).getDeregister().getRegId());
    assertTrue(fixture.link.halfClosed());
    assertEquals(List.of(at(Engine.SETTLE)), fixture.clock.pending(Engine.SESSION_SETTLE));
    assertFalse(ended.isDone());

    fixture.link.serverEnds(CLOSED);
    assertEquals(new Ended.Drained(), Background.await(ended));
    assertTrue(fixture.link.cancelled());
  }

  @Test
  void aNodeThatNeverEndsTheStreamAfterADrainIsLeftAfterTheSettleBound() {
    EngineFixture fixture = one(DRAIN);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE);
    fixture.shutdown.request();
    fixture.serverSends(drained());
    fixture.advance(Engine.SETTLE.minusNanos(1));
    assertFalse(ended.isDone());
    fixture.advance(Duration.ofNanos(1));
    assertEquals(new Ended.Drained(), Background.await(ended));
  }

  @Test
  void whatTheNodeSendsWhileTheSessionSettlesIsReadAndLeftAlone() {
    EngineFixture fixture = one(DRAIN);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE);
    fixture.shutdown.request();
    fixture.serverSends(drained());
    fixture.serverSends(ack());
    assertFalse(ended.isDone());
    fixture.link.serverEnds(CLOSED);
    assertEquals(new Ended.Drained(), Background.await(ended));
  }

  @Test
  void aNodeThatDoesNotAcknowledgeADrainIsNotWaitedForWhenNoAttemptRuns() {
    EngineFixture fixture = one(DRAIN);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE);
    fixture.shutdown.request();
    fixture.quiet();
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.GRANT, FrameCase.DRAIN, FrameCase.DEREGISTER),
        fixture.sentKinds());
    fixture.link.serverEnds(CLOSED);
    assertEquals(new Ended.Drained(), Background.await(ended));
  }

  @Test
  void aShutdownAskedForBeforeTheWelcomeDrainsAsSoonAsTheSessionIsOpenAndAskingTwiceDrainsOnce() {
    EngineFixture fixture = one(DRAIN);
    fixture.shutdown.request();
    fixture.shutdown.request();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1")));
    assertEquals(List.of(FrameCase.REGISTER, FrameCase.DRAIN), fixture.sentKinds());
    fixture.link.serverEnds(CLOSED);
    assertEquals(new Ended.Drained(), Background.await(ended));
  }

  @Test
  void aRegistrationWaitsForItsHandlersUntilItsDrainTimeoutAndThenTheResponderLeaves() {
    EngineFixture fixture = one(DRAIN);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE);
    fixture.quiet();
    Seeding.begin(fixture.attempts, RUNNING);
    fixture.shutdown.request();
    fixture.serverSends(drained());
    assertFalse(ended.isDone());
    fixture.advance(DRAIN.minusNanos(1));
    assertFalse(ended.isDone());
    fixture.advance(Duration.ofNanos(1));
    fixture.link.serverEnds(CLOSED);
    assertEquals(new Ended.Drained(), Background.await(ended));
    assertEquals(
        FrameCase.DEREGISTER, fixture.sent().get(fixture.sent().size() - 1).getFrameCase());
  }

  @Test
  void eachRegistrationIsDrainedAtItsOwnDeadlineAndTheSessionLeavesWhenTheLastIsPast()
      throws Exception {
    Draft quick = RegistrationTest.draft("g1", 1);
    quick.drainTimeout = DRAIN;
    Draft slow = RegistrationTest.draft("g2", 1);
    slow.drainTimeout = DRAIN.multipliedBy(2);
    EngineFixture fixture =
        new EngineFixture(
            Registrations.of(
                List.of(
                    new Declared(quick, RegistrationTest.handlers("a.v1.S/M")),
                    new Declared(slow, RegistrationTest.handlers("b.v1.S/M")))),
            DRAIN.multipliedBy(2));
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE, TWO);
    fixture.engine.registrations().charge(Optional.of(TWO), Optional.of(RUNNING));
    fixture.quiet();
    Seeding.begin(fixture.attempts, RUNNING);
    fixture.shutdown.request();
    fixture.serverSends(drained());
    assertEquals(List.of(at(DRAIN)), fixture.clock.pending(Engine.SESSION_DRAIN));

    fixture.advance(DRAIN);
    assertFalse(ended.isDone());
    assertEquals(List.of(at(DRAIN.multipliedBy(2))), fixture.clock.pending(Engine.SESSION_DRAIN));
    fixture.advance(DRAIN);
    fixture.link.serverEnds(CLOSED);
    assertEquals(new Ended.Drained(), Background.await(ended));
  }

  @Test
  void
      aRegistrationWhoseHandlersAreDoneLeavesAsSoonAsTheNodeIsDoneSendingEvenBeforeAnotherOnesDeadline()
          throws Exception {
    Draft quick = RegistrationTest.draft("g1", 1);
    quick.drainTimeout = DRAIN;
    Draft slow = RegistrationTest.draft("g2", 1);
    slow.drainTimeout = DRAIN.multipliedBy(2);
    EngineFixture fixture =
        new EngineFixture(
            Registrations.of(
                List.of(
                    new Declared(quick, RegistrationTest.handlers("a.v1.S/M")),
                    new Declared(slow, RegistrationTest.handlers("b.v1.S/M")))),
            DRAIN.multipliedBy(2));
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE, TWO);
    fixture.engine.registrations().charge(Optional.of(ONE), Optional.of(RUNNING));
    fixture.quiet();
    Seeding.begin(fixture.attempts, RUNNING);
    fixture.shutdown.request();
    fixture.serverSends(drained());
    fixture.advance(DRAIN);
    fixture.link.serverEnds(CLOSED);
    assertEquals(new Ended.Drained(), Background.await(ended));
  }

  @Test
  void noCreditIsGrantedOnceADrainBegan() {
    EngineFixture fixture = one(DRAIN);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE);
    fixture.quiet();
    Seeding.begin(fixture.attempts, RUNNING);
    fixture.shutdown.request();
    fixture.quiet();
    fixture.attempts.gone(RUNNING);
    fixture.serverSends(ack());
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.GRANT, FrameCase.DRAIN), fixture.sentKinds());
    fixture.advance(DRAIN);
    fixture.link.serverEnds(CLOSED);
    Background.await(ended);
  }

  @Test
  void aDrainedThatNothingAskedForIsAViolation() {
    EngineFixture fixture = one(DRAIN);
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "drain_ack"), ONE);
    fixture.serverSends(drained());
    ServeException error = assertInstanceOf(Ended.Failed.class, Background.await(ended)).error();
    assertEquals(ServeException.Kind.VIOLATED, error.kind());
    assertEquals(
        "the node broke the session protocol: the session carried DRAINED, which a responder that"
            + " asked no drain never receives",
        error.getMessage());
  }
}
