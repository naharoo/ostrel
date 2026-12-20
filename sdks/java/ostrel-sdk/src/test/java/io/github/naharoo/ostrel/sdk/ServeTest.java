package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.DriveFixture.welcome;
import static io.github.naharoo.ostrel.sdk.EngineFixture.frame;
import static io.github.naharoo.ostrel.sdk.EngineFixture.registered;
import static org.junit.jupiter.api.Assertions.assertDoesNotThrow;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.Register;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.atomic.AtomicBoolean;
import org.junit.jupiter.api.Test;

class ServeTest {
  private static final RegId ONE = RegistrationsTest.ONE;
  private static final RpcStatus CLOSED = new RpcStatus(RpcCode.OK, "", true, false);
  private static final RpcStatus DENIED =
      new RpcStatus(RpcCode.PERMISSION_DENIED, "not yours", true, false);

  private final ManualTime clock = ManualTime.startingAt(Instant.parse("2026-12-19T10:00:00Z"));
  private final ScriptedRpcs rpcs = new ScriptedRpcs();
  private final Gateway gateway =
      new Gateway(
          rpcs,
          NumberedTokens.over(new NumberedTokens(), clock),
          Backoff.drawnBy(window -> window),
          clock.time(),
          Bounds.defaults());

  private Serve serve(String... ops) {
    return new Serve(gateway, RegistrationTest.handlers(ops));
  }

  private FakeLink opens() {
    FakeLink link = new FakeLink();
    rpcs.willSession(ScriptedRpcs.answered(link, 1));
    return link;
  }

  private static Register register(FakeLink link, int index) {
    return link.sent().get(index).getRegister();
  }

  private static ServeException causeOf(CompletableFuture<Void> future) {
    ExecutionException failed = assertThrows(ExecutionException.class, future::get);
    return assertInstanceOf(ServeException.class, failed.getCause());
  }

  private void welcomedAndRegistered(FakeLink link) {
    rpcs.awaitSessions(1);
    link.serverSends(frame(welcome("s1")));
    link.serverSends(registered("registration", ONE));
    link.awaitSent(2);
  }

  @Test
  void theSettingsOfARegistrationAreWhatTheNodeIsAskedForAndItsOwnLabelsBeatTheResponders() {
    FakeLink link = opens();
    Responder responder =
        serve("a.v1.S/M", "a.v1.S/N")
            .group("g1")
            .capacity(3)
            .only("a.v1.S/N")
            .label("zone", "b")
            .label("env", "y")
            .responderLabel("zone", "a")
            .responderLabel("rack", "r1")
            .responderLabel("env", "x")
            .start();
    rpcs.awaitSessions(1);
    link.serverSends(frame(welcome("s1")));
    link.awaitSent(1);
    Register register = register(link, 0);
    assertEquals("g1", register.getGroup());
    assertEquals(3, register.getCapacity());
    assertEquals(List.of("a.v1.S/N"), register.getOpsList());
    assertEquals(Map.of("env", "y", "rack", "r1", "zone", "b"), register.getLabelsMap());
    assertEquals(List.of("env", "rack", "zone"), List.copyOf(register.getLabelsMap().keySet()));
    responder.shutdown();
    link.serverEnds(CLOSED);
    responder.close();
  }

  @Test
  void eachSettingNarrowsTheRegistrationDeclaredLastAndTheyAreAskedForInDeclarationOrder() {
    FakeLink link = opens();
    Responder responder =
        serve("a.v1.S/M")
            .group("g1")
            .capacity(2)
            .label("part", "first")
            .andServe(RegistrationTest.handlers("b.v1.S/M"))
            .group("g2")
            .capacity(5)
            .label("part", "second")
            .responderLabel("zone", "z")
            .start();
    rpcs.awaitSessions(1);
    link.serverSends(frame(welcome("s1")));
    link.awaitSent(2);
    assertEquals(
        List.of("g1", "g2"), List.of(register(link, 0).getGroup(), register(link, 1).getGroup()));
    assertEquals(
        List.of(2, 5), List.of(register(link, 0).getCapacity(), register(link, 1).getCapacity()));
    assertEquals(Map.of("part", "first", "zone", "z"), register(link, 0).getLabelsMap());
    assertEquals(Map.of("part", "second", "zone", "z"), register(link, 1).getLabelsMap());
    responder.shutdown();
    link.serverEnds(CLOSED);
    responder.close();
  }

  @Test
  void theDrainTimeoutOfARegistrationIsItsOwnAndTheResponderWaitsForTheLongest() {
    Serve serve =
        serve("a.v1.S/M")
            .group("g1")
            .capacity(1)
            .drainTimeout(Duration.ofSeconds(5))
            .andServe(RegistrationTest.handlers("b.v1.S/M"))
            .group("g2")
            .capacity(1)
            .drainTimeout(Duration.ofSeconds(9));
    assertEquals(Duration.ofSeconds(9), serve.registrations().longestDrainTimeout());
    Serve defaulted = serve("a.v1.S/M").group("g1").capacity(1);
    assertEquals(Draft.DEFAULT_DRAIN_TIMEOUT, defaulted.registrations().longestDrainTimeout());
  }

  @Test
  void aRegistrationDeclaredWronglyIsRefusedBeforeAnythingIsSent() {
    ServeException noGroup =
        assertThrows(ServeException.class, () -> serve("a.v1.S/M").capacity(1).start());
    assertEquals(ServeException.Kind.REGISTRATION, noGroup.kind());
    assertEquals(
        "registration 1: a responder serves in a group, and none was named", noGroup.getMessage());
    ServeException noCapacity =
        assertThrows(ServeException.class, () -> serve("a.v1.S/M").group("g1").start());
    assertEquals(
        "registration 1 (group `g1`): a responder needs a capacity, and none was set",
        noCapacity.getMessage());
    ServeException none =
        assertThrows(ServeException.class, () -> serve("a.v1.S/M").group("g1").capacity(0).start());
    assertEquals(
        "registration 1 (group `g1`): the capacity is no capacity: a capacity of zero serves no invocation",
        none.getMessage());
    assertEquals(List.of(), rpcs.sessions());
  }

  @Test
  void aResponderIsReadyOnceTheNodeHoldsItsRegistrationsAndShutdownDrainsItOnce() {
    FakeLink link = opens();
    Responder responder = serve("a.v1.S/M").group("g1").capacity(2).start();
    CompletableFuture<Void> ready = responder.ready();
    welcomedAndRegistered(link);
    assertDoesNotThrow(() -> ready.get());
    assertFalse(responder.ended().isDone());

    responder.shutdown();
    responder.shutdown();
    CompletableFuture<Void> ended = responder.ended();
    link.awaitSent(4);
    assertEquals(
        List.of(FrameCase.REGISTER, FrameCase.GRANT, FrameCase.DRAIN, FrameCase.DEREGISTER),
        link.sent().stream().map(SessionClientFrame::getFrameCase).toList());
    assertFalse(ended.isDone());
    link.serverEnds(CLOSED);
    assertDoesNotThrow(() -> ended.get());
    assertEquals(4, link.sent().size());
  }

  @Test
  void aResponderTheNodeRefusesFailsReadyAndEndedWithTheSameReasonAndClosingItDoesNotThrow() {
    rpcs.willSession(ScriptedRpcs.failed(DENIED, 1));
    Responder responder = serve("a.v1.S/M").group("g1").capacity(1).start();
    ServeException ended = causeOf(responder.ended());
    ServeException ready = causeOf(responder.ready());
    assertEquals(ServeException.Kind.REFUSED, ended.kind());
    assertEquals("the node refused the session PERMISSION_DENIED: not yours", ended.getMessage());
    assertEquals(ended, ready);
    responder.close();
  }

  @Test
  void whatAProgramDoesWithTheFuturesOfAResponderDoesNotChangeTheResponder() {
    FakeLink link = opens();
    Responder responder = serve("a.v1.S/M").group("g1").capacity(1).start();
    assertTrue(responder.ready().cancel(true));
    assertTrue(responder.ended().cancel(true));
    assertFalse(responder.ready().isCancelled());
    assertFalse(responder.ended().isDone());
    welcomedAndRegistered(link);
    responder.shutdown();
    link.awaitSent(4);
    link.serverEnds(CLOSED);
    responder.close();
  }

  @Test
  void closingAResponderDrainsItAndWaitsForItToStop() {
    FakeLink link = opens();
    Responder responder = serve("a.v1.S/M").group("g1").capacity(1).start();
    welcomedAndRegistered(link);
    CompletableFuture<Void> closing =
        Background.run(() -> {
          responder.close();
          return null;
        });
    link.awaitSent(4);
    assertFalse(closing.isDone());
    link.serverEnds(CLOSED);
    Background.await(closing);
    assertTrue(responder.ended().isDone());
  }

  @Test
  void aResponderThatCrashesFailsReadyAndEndedWithWhatItCrashedWith() {
    Responder responder = serve("a.v1.S/M").group("g1").capacity(1).start();
    ExecutionException ended =
        assertThrows(ExecutionException.class, () -> responder.ended().get());
    assertInstanceOf(AssertionError.class, ended.getCause());
    ExecutionException ready =
        assertThrows(ExecutionException.class, () -> responder.ready().get());
    assertEquals(ended.getCause(), ready.getCause());
  }

  @Test
  void runServesUntilTheResponderEndsAndThrowsWhatEndedIt() {
    rpcs.willSession(ScriptedRpcs.failed(DENIED, 1));
    ServeException ended =
        assertThrows(ServeException.class, () -> serve("a.v1.S/M").group("g1").capacity(1).run());
    assertEquals(ServeException.Kind.REFUSED, ended.kind());
  }

  @Test
  void aThreadInterruptedWhileItRunsAResponderDrainsItAndKeepsItsInterrupt() {
    FakeLink link = opens();
    AtomicBoolean interruptedAfter = new AtomicBoolean();
    CompletableFuture<Void> returned = new CompletableFuture<>();
    Thread runner =
        new Thread(() -> {
          serve("a.v1.S/M").group("g1").capacity(1).run();
          interruptedAfter.set(Thread.currentThread().isInterrupted());
          returned.complete(null);
        });
    runner.setDaemon(true);
    runner.start();
    welcomedAndRegistered(link);
    runner.interrupt();
    link.awaitSent(4);
    assertFalse(returned.isDone());
    link.serverEnds(CLOSED);
    Background.await(returned);
    assertTrue(interruptedAfter.get());
  }

  @Test
  void aClientServesOverItsOwnGatewayWithTheTokenItHolds() {
    FakeLink link = opens();
    Ostrel ostrel = new Ostrel(new Calls(gateway), () -> {});
    Responder responder =
        ostrel.serve(RegistrationTest.handlers("a.v1.S/M")).group("g1").capacity(1).start();
    welcomedAndRegistered(link);
    assertEquals(new AccessToken("tok-1"), rpcs.sessions().get(0).token());
    responder.shutdown();
    link.awaitSent(4);
    link.serverEnds(CLOSED);
    responder.close();
  }
}
