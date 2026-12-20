package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttemptRef;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import io.github.naharoo.ostrel.sdk.wire.Welcome;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/**
 * One responder engine on a manual clock, with the node's side of its Session in the test's hands.
 */
final class EngineFixture {
  static final Duration LEASE = Duration.ofSeconds(20);
  static final Duration BEAT = Duration.ofSeconds(7);
  static final Duration WELCOME_BOUND = Duration.ofSeconds(2);

  final ManualTime clock = ManualTime.startingAt(Instant.parse("2026-12-19T10:00:00Z"));
  final Time time = clock.time();
  final Mailbox mailbox = new Mailbox();
  FakeLink link = new FakeLink();
  final Attempts attempts;
  final CompletableFuture<Void> ready = new CompletableFuture<>();
  final AtomicReference<Object> token = new AtomicReference<>(new AccessToken("t1"));
  final Engine engine;
  final Shutdown shutdown;
  private CompletableFuture<Ended> serving;
  private BooleanSupplier handlersSettled;
  private Runnable betweenObservations = () -> {};

  EngineFixture(Registrations registrations, Duration drainTimeout) {
    this.attempts = new Attempts(time, () -> mailbox.post(new Event.Wake()));
    this.engine = new Engine(time, mailbox, this::currentToken, registrations, attempts, ready);
    this.shutdown = new Shutdown(time, mailbox, drainTimeout);
    this.handlersSettled = () -> attempts.handlersStarted() == 0;
    this.link.givesUpWhen(this::nothingMoreWillHappen);
  }

  /** Tells the fixture how to know that every handler that was started is parked or done. */
  void watchHandlers(BooleanSupplier settled) {
    this.handlersSettled = settled;
  }

  /**
   * Hands a test what happens between the two things {@link #nothingMoreWillHappen} observes, so
   * that a test holds open by construction a race between the mailbox and a handler's end instead
   * of waiting for the machine to interleave them.
   */
  void actBetweenObservations(Runnable act) {
    this.betweenObservations = act;
  }

  /**
   * Whether no frame, no event and no handler report can still come: the engine waits with nothing
   * to take and every handler is parked or done, while a clock only the test moves is the only
   * thing left to wake anything.
   *
   * <p>This holds only of a state that stood still while it was read. A handler queues its result
   * and wakes the engine before it is accounted as ended, so each reading on its own is of a
   * different instant: the mailbox read before a wake is idle and the handlers read after it are
   * all ended, a state in which the engine still owes the result a frame. Nothing was posted while
   * the readings were taken is what tells the two apart, and the engine goes idle only once it has
   * written everything that was due.
   */
  boolean nothingMoreWillHappen() {
    long woken = mailbox.postedCount();
    boolean settled = handlersSettled.getAsBoolean();
    betweenObservations.run();
    return settled && mailbox.isIdle() && mailbox.postedCount() == woken;
  }

  private AccessToken currentToken() throws TokenException {
    Object held = token.get();
    if (held instanceof TokenException failure) {
      throw failure;
    }
    return (AccessToken) held;
  }

  /** The node is reached again on a new stream. */
  void reconnect() {
    link = new FakeLink();
    link.givesUpWhen(this::nothingMoreWillHappen);
  }

  static Moment at(long seconds) {
    return Moment.START.plus(Duration.ofSeconds(seconds));
  }

  static Moment at(Duration span) {
    return Moment.START.plus(span);
  }

  CompletableFuture<Ended> serve(boolean resuming) {
    CompletableFuture<Ended> ended =
        Background.run(() -> engine.serveSession(link, resuming, WELCOME_BOUND, shutdown));
    serving = ended;
    quiet();
    return ended;
  }

  /** Waits until the engine has taken everything and waits for more, or has ended the session. */
  void quiet() {
    mailbox.awaitIdleOrFinished(serving);
  }

  static Welcome.Builder welcome(String sessionId, String... capabilities) {
    return Welcome.newBuilder()
        .setSessionId(sessionId)
        .setNodeId("n_1")
        .addAllCapabilities(List.of(capabilities))
        .setLeaseTtl(Durations.toProto(LEASE))
        .setHeartbeatInterval(Durations.toProto(BEAT))
        .setSdkStatus(io.github.naharoo.ostrel.sdk.wire.SdkStatus.SUPPORTED);
  }

  static SessionServerFrame frame(Welcome.Builder welcome) {
    return SessionServerFrame.newBuilder().setWelcome(welcome).build();
  }

  static SessionServerFrame registered(String regRef, RegId id) {
    return SessionServerFrame.newBuilder()
        .setRegistered(
            io.github.naharoo.ostrel.sdk.wire.Registered.newBuilder()
                .setRegRef(regRef)
                .setRegId(id.value()))
        .build();
  }

  /** The node sends a frame and the engine has taken it and gone back to waiting. */
  void serverSends(SessionServerFrame frame) {
    link.serverSends(frame);
    quiet();
  }

  /** The clock moves and the engine has taken everything that came due and gone back to waiting. */
  void advance(Duration span) {
    long before = mailbox.postedCount();
    clock.advance(span);
    quiet();
    if (mailbox.postedCount() < before) {
      throw new AssertionError("the mailbox lost events");
    }
  }

  List<SessionClientFrame> sent() {
    return link.sent();
  }

  List<SessionClientFrame.FrameCase> sentKinds() {
    return link.sent().stream().map(SessionClientFrame::getFrameCase).toList();
  }

  /** Waits until the mailbox has been posted {@code total} events and its taker is idle again. */
  void awaitPosted(long total) {
    long deadline = System.nanoTime() + FakeLink.patience().toNanos();
    while (mailbox.postedCount() < total) {
      if (System.nanoTime() > deadline) {
        throw new AssertionError(
            "expected " + total + " events posted, saw " + mailbox.postedCount());
      }
      Thread.onSpinWait();
    }
    quiet();
  }

  /** Waits until that many handlers ended, each after it queued its end and woke the engine. */
  void awaitHandlersEnded(int count) {
    long deadline = System.nanoTime() + FakeLink.patience().toNanos();
    while (attempts.handlersEnded() < count) {
      if (System.nanoTime() > deadline) {
        throw new AssertionError(
            "expected " + count + " handlers ended, saw " + attempts.handlersEnded());
      }
      Thread.onSpinWait();
    }
  }

  static AttemptRef ref(String call, int attempt) {
    return new AttemptKey(call, "", attempt).toWire();
  }

  /** Welcomes the Session and confirms every registration, in declaration order. */
  void welcomeAndRegister(Welcome.Builder welcome, RegId... ids) {
    serverSends(frame(welcome));
    for (int index = 0; index < ids.length; index++) {
      serverSends(registered(index == 0 ? "registration" : "registration-" + index, ids[index]));
    }
  }
}
