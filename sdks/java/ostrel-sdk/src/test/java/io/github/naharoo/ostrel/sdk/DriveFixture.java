package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.Welcome;
import java.time.Duration;
import java.time.Instant;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;

/** A responder's drive loop on a manual clock, over a gateway whose Sessions a test scripts. */
final class DriveFixture {
  static final Duration LONG_LEASE = Duration.ofMinutes(10);

  final ManualTime clock = ManualTime.startingAt(Instant.parse("2026-12-19T10:00:00Z"));
  final ScriptedRpcs rpcs = new ScriptedRpcs();
  final NumberedTokens source = new NumberedTokens();
  final Gateway gateway =
      new Gateway(
          rpcs,
          NumberedTokens.over(source, clock),
          Backoff.drawnBy(window -> window),
          clock.time(),
          Bounds.defaults());
  final Mailbox mailbox = new Mailbox();
  final Attempts attempts;
  final CompletableFuture<Void> ready = new CompletableFuture<>();
  final Engine engine;
  final Shutdown shutdown;
  final Drive drive;
  CompletableFuture<Optional<ServeException>> running;
  private long generations;

  DriveFixture(Registrations registrations, Duration drainTimeout) {
    this.attempts = new Attempts(clock.time(), () -> mailbox.post(new Event.Wake()));
    this.engine =
        new Engine(clock.time(), mailbox, gateway::currentToken, registrations, attempts, ready);
    this.shutdown = new Shutdown(clock.time(), mailbox, drainTimeout);
    this.drive = new Drive(gateway, engine, mailbox, shutdown);
  }

  void start() {
    running = Background.run(drive::run);
  }

  /** The node will answer the next Session rpc, and the link is its side of it. */
  FakeLink willOpen() {
    FakeLink link = new FakeLink();
    rpcs.willSession(ScriptedRpcs.answered(link, ++generations));
    return link;
  }

  /** The node will take the next Session rpc and answer it when the test completes the answer. */
  Asking<SessionLink> willOpenLater() {
    Asking<SessionLink> asking =
        new Asking<>(
            new CompletableFuture<>(), new CompletableFuture<>(), new Generation(++generations));
    rpcs.willSession(asking);
    return asking;
  }

  /** The node will take the next Session rpc and never answer it. */
  Asking<SessionLink> willSilence() {
    return willOpenLater();
  }

  Moment now() {
    return clock.time().now();
  }

  static Moment at(Duration span) {
    return Moment.START.plus(span);
  }

  static Welcome.Builder welcome(String sessionId, String... capabilities) {
    return EngineFixture.welcome(sessionId, capabilities)
        .setLeaseTtl(Durations.toProto(LONG_LEASE))
        .setHeartbeatInterval(Durations.toProto(LONG_LEASE.dividedBy(2)));
  }
}
