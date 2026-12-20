package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.EngineFixture.at;
import static io.github.naharoo.ostrel.sdk.EngineFixture.frame;
import static io.github.naharoo.ostrel.sdk.EngineFixture.registered;
import static io.github.naharoo.ostrel.sdk.EngineFixture.welcome;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.Hello;
import io.github.naharoo.ostrel.sdk.wire.Register;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class EngineResumeTest {
  private static final RegId ONE = RegistrationsTest.ONE;
  private static final RegId TWO = RegistrationsTest.TWO;
  private static final RpcStatus GONE = new RpcStatus(RpcCode.UNAVAILABLE, "gone", false, false);

  private static EngineFixture two() {
    return new EngineFixture(RegistrationsTest.two(), Duration.ofSeconds(30));
  }

  private static Hello hello(Engine.Opening opening) {
    return opening.hello().getHello();
  }

  private static void sessionEnds(EngineFixture fixture, CompletableFuture<Ended> ended) {
    fixture.link.serverEnds(GONE);
    Background.await(ended);
  }

  @Test
  void aFirstSessionIsOpenedWithNothingToResume() {
    EngineFixture fixture = two();
    Engine.Opening opening = fixture.engine.opening();
    assertFalse(opening.resuming());
    assertFalse(hello(opening).hasResume());
    assertEquals(Capabilities.RESPONDER, hello(opening).getCapabilitiesList());
  }

  @Test
  void aNodeThatListedResumeIsAskedToResumeWithTheRegistrationsItHeldAndTheAttemptsInFlight() {
    EngineFixture fixture = two();
    Seeding.begin(fixture.attempts, new AttemptKey(AttemptKeyTest.CALL_B, "", 1));
    Seeding.begin(fixture.attempts, new AttemptKey(AttemptKeyTest.CALL_A, "", 1));
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "resume"), ONE, TWO);
    sessionEnds(fixture, ended);

    Engine.Opening opening = fixture.engine.opening();
    assertTrue(opening.resuming());
    assertEquals("s1", hello(opening).getResume().getPreviousSessionId());
    List<Register> held = hello(opening).getResume().getRegistrationsList();
    assertEquals(List.of(ONE.value(), TWO.value()), held.stream().map(Register::getRegId).toList());
    assertEquals(
        List.of("registration", "registration-1"), held.stream().map(Register::getRegRef).toList());
    assertEquals(
        List.of(
            new AttemptKey(AttemptKeyTest.CALL_A, "", 1).toWire(),
            new AttemptKey(AttemptKeyTest.CALL_B, "", 1).toWire()),
        hello(opening).getResume().getInFlightList());
  }

  @Test
  void aNodeThatDidNotListResumeIsNotAskedToResume() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> ended = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1"), ONE, TWO);
    sessionEnds(fixture, ended);
    assertFalse(fixture.engine.opening().resuming());
  }

  @Test
  void aResumedSessionWritesNoRegisterForARegistrationTheNodeReBindsAndBeatsAtOnceWhenAllAreBack() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> first = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "resume"), ONE, TWO);
    sessionEnds(fixture, first);

    fixture.reconnect();
    CompletableFuture<Ended> second = fixture.serve(true);
    fixture.serverSends(frame(welcome("s2", "resume")));
    assertEquals(List.of(), fixture.sent());
    assertFalse(fixture.engine.wasRegistered());
    fixture.serverSends(registered("registration", ONE));
    assertEquals(List.of(), fixture.sent());
    fixture.serverSends(registered("registration-1", TWO));
    assertEquals(
        List.of(FrameCase.GRANT, FrameCase.GRANT, FrameCase.HEARTBEAT), fixture.sentKinds());
    assertTrue(fixture.engine.wasRegistered());
    assertEquals(
        List.of(at(Duration.ofSeconds(0).plus(EngineFixture.BEAT))),
        fixture.clock.pending(Engine.SESSION_HEARTBEAT));
    sessionEnds(fixture, second);
  }

  @Test
  void
      theBeatAResumedSessionWritesOnceEveryRegistrationIsBackIsFollowedByTheNextAFullIntervalLater() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> first = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "resume"), ONE, TWO);
    sessionEnds(fixture, first);

    fixture.reconnect();
    CompletableFuture<Ended> second = fixture.serve(true);
    fixture.serverSends(frame(welcome("s2", "resume")));
    fixture.advance(Duration.ofSeconds(3));
    fixture.serverSends(registered("registration", ONE));
    fixture.serverSends(registered("registration-1", TWO));
    assertEquals(
        List.of(FrameCase.GRANT, FrameCase.GRANT, FrameCase.HEARTBEAT), fixture.sentKinds());
    assertEquals(
        List.of(at(Duration.ofSeconds(3).plus(EngineFixture.BEAT))),
        fixture.clock.pending(Engine.SESSION_HEARTBEAT));
    sessionEnds(fixture, second);
  }

  @Test
  void aResumedSessionAsksForTheRegistrationsTheNodeLostAndOnlyThose() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> first = fixture.serve(false);
    fixture.serverSends(frame(welcome("s1", "resume")));
    fixture.serverSends(registered("registration", ONE));
    sessionEnds(fixture, first);
    assertEquals(
        List.of(ONE.value()),
        hello(fixture.engine.opening()).getResume().getRegistrationsList().stream()
            .map(Register::getRegId)
            .toList());

    fixture.reconnect();
    CompletableFuture<Ended> second = fixture.serve(true);
    fixture.serverSends(frame(welcome("s2", "resume")));
    assertEquals(
        List.of("registration-1"),
        fixture.sent().stream().map(sent -> sent.getRegister().getRegRef()).toList());
    assertEquals("", fixture.sent().get(0).getRegister().getRegId());
    sessionEnds(fixture, second);
  }

  @Test
  void aNodeThatDoesNotResumeIsAskedForEveryRegistrationAgainWithoutTheIdsItGave() {
    EngineFixture fixture = two();
    CompletableFuture<Ended> first = fixture.serve(false);
    fixture.welcomeAndRegister(welcome("s1", "resume"), ONE, TWO);
    sessionEnds(fixture, first);

    fixture.reconnect();
    CompletableFuture<Ended> second = fixture.serve(true);
    fixture.serverSends(frame(welcome("s2")));
    assertEquals(
        List.of("registration", "registration-1"),
        fixture.sent().stream().map(sent -> sent.getRegister().getRegRef()).toList());
    assertEquals(
        List.of("", ""),
        fixture.sent().stream().map(sent -> sent.getRegister().getRegId()).toList());
    sessionEnds(fixture, second);
  }
}
