package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.Optional;

/**
 * The loop that keeps a responder connected: it opens a Session, serves it until it ends, and
 * decides from how it ended whether to open another, after how long, or to stop.
 */
final class Drive {
  static final Wait RECONNECT_BACKOFF = Wait.named("sdk-reconnect-backoff");
  static final Wait RECONNECT_DEADLINE = Wait.named("sdk-reconnect-deadline");

  /**
   * How long a Session that opened with a renewed token must stay open for the node to be taken to
   * accept that token: a Session that ends UNAUTHENTICATED sooner, after a renewal, ends the
   * responder.
   */
  static final Duration RENEWED_TOKEN_HELD = Duration.ofSeconds(60);

  private static final System.Logger LOG = System.getLogger(Drive.class.getName());

  /** What opening a Session came to. */
  private sealed interface Open {
    record Linked(SessionLink link, Duration welcomeBound) implements Open {}

    record Failed(RpcFailed failed) implements Open {}

    /** Shutdown ended the wait, and nothing is left to wait for. */
    record Abandoned() implements Open {}

    /** The responder stopped waiting for a node and opens again. */
    record Restart() implements Open {}
  }

  /** One opening that may be given up, whose Session is then cancelled if it still arrives. */
  private static final class Opening {
    private boolean abandoned;
    private SessionLink late;

    synchronized void abandon() {
      abandoned = true;
      if (late != null) {
        late.cancel();
      }
    }

    synchronized void arrived(SessionLink link) {
      if (abandoned) {
        link.cancel();
      } else {
        late = link;
      }
    }

    synchronized void taken() {
      late = null;
    }
  }

  private final Gateway gateway;
  private final Engine engine;
  private final Mailbox mailbox;
  private final Shutdown shutdown;
  private final Time time;
  private int failures;
  private int unanswered;
  private boolean renewed;

  Drive(Gateway gateway, Engine engine, Mailbox mailbox, Shutdown shutdown) {
    this.gateway = gateway;
    this.engine = engine;
    this.mailbox = mailbox;
    this.shutdown = shutdown;
    this.time = gateway.time();
  }

  /**
   * Serves until a failure no other node would answer differently, or until a shutdown drained the
   * responder.
   *
   * @return why the responder stopped, or nothing when it drained in order
   */
  Optional<ServeException> run() {
    Optional<ServeException> ended;
    try {
      ended = loop();
    } catch (RuntimeException | Error crash) {
      engine.crashed(crash);
      throw crash;
    }
    engine.notReady(ended);
    return ended;
  }

  private Optional<ServeException> loop() {
    while (true) {
      Optional<Moment> deadline = shutdown.deadline();
      if (deadline.isPresent()
          && (!engine.hasAttempts() || time.now().compareTo(deadline.get()) >= 0)) {
        return Optional.empty();
      }
      Engine.Opening opening = engine.opening();
      Open opened = open(opening, deadline);
      switch (opened) {
        case Open.Restart restart -> {
          continue;
        }
        case Open.Abandoned abandoned -> {
          return Optional.empty();
        }
        case Open.Failed failed -> {
          Optional<ServeException> ends = unopened(failed.failed());
          if (ends.isPresent()) {
            return ends;
          }
          backoff();
        }
        case Open.Linked linked -> {
          unanswered = 0;
          Moment sessionOpened = time.now();
          Ended ended =
              engine.serveSession(
                  linked.link(), opening.resuming(), linked.welcomeBound(), shutdown);
          Optional<ServeException> ends = after(ended, sessionOpened);
          if (ends.isPresent() || ended instanceof Ended.Drained) {
            return ends;
          }
        }
      }
    }
  }

  private Open open(Engine.Opening opening, Optional<Moment> deadline) {
    Duration bound = openBound(unanswered, gateway.bounds());
    Object ticket = new Object();
    Opening attempt = new Opening();
    Timer deadlineTimer = new Timer(time, mailbox, RECONNECT_DEADLINE);
    deadline.ifPresent(deadlineTimer::at);
    boolean shutDownBefore = shutdown.requestedAt().isPresent();
    Thread.ofVirtual()
        .name("ostrel-session-open")
        .start(() -> {
          try {
            gateway.holdToken();
            SessionLink link = gateway.session(opening.hello(), bound);
            attempt.arrived(link);
            mailbox.post(new Event.Opened(ticket, Optional.of(link), Optional.empty()));
          } catch (RpcFailed failed) {
            mailbox.post(new Event.Opened(ticket, Optional.empty(), Optional.of(failed)));
          } catch (RuntimeException | Error crash) {
            mailbox.post(new Event.Crashed(ticket, crash));
          }
        });
    boolean shutDownSeen = shutDownBefore;
    try {
      while (true) {
        Event event = mailbox.take();
        if (event instanceof Event.Opened answered && answered.ticket().equals(ticket)) {
          attempt.taken();
          return answered
              .link()
              .<Open>map(link -> new Open.Linked(link, bound))
              .orElseGet(() -> new Open.Failed(answered.failed().orElseThrow()));
        }
        if (event instanceof Event.Crashed crashed && crashed.ticket().equals(ticket)) {
          attempt.abandon();
          if (crashed.cause() instanceof Error error) {
            throw error;
          }
          throw (RuntimeException) crashed.cause();
        }
        boolean newShutdown = event instanceof Event.ShutdownRequested && !shutDownSeen;
        if (newShutdown || (event instanceof Event.Due due && deadlineTimer.isCurrent(due))) {
          attempt.abandon();
          return engine.hasAttempts() ? new Open.Restart() : new Open.Abandoned();
        }
      }
    } finally {
      deadlineTimer.cancel();
    }
  }

  /**
   * Whether a Session that could not be opened is worth opening again, which only what no other
   * attempt would change is not.
   */
  private Optional<ServeException> unopened(RpcFailed failed) {
    return switch (failed.kind()) {
      case NO_NODE_ANSWERED -> {
        LOG.log(
            System.Logger.Level.INFO,
            "no node answered the session; the responder opens it again on a new connection");
        unanswered++;
        yield Optional.empty();
      }
      case UNWRITTEN -> {
        LOG.log(System.Logger.Level.INFO, "no node took the opening of the session");
        yield Optional.empty();
      }
      case REFUSED -> {
        if (failed.code().isTransient()) {
          LOG.log(
              System.Logger.Level.INFO,
              "the node refused the session " + failed.code() + ": " + failed.getMessage());
          yield Optional.empty();
        }
        yield Optional.of(ServeException.refused(failed.code(), failed.getMessage()));
      }
      case NO_TOKEN -> {
        TokenException cause = failed.tokenFailure();
        if (cause.isTransient()) {
          LOG.log(
              System.Logger.Level.INFO,
              "the responder has no access token yet: " + cause.getMessage());
          yield Optional.empty();
        }
        yield Optional.of(ServeException.noToken(cause));
      }
      case VIOLATED -> Optional.of(ServeException.refused(RpcCode.INTERNAL, failed.getMessage()));
    };
  }

  private Optional<ServeException> after(Ended ended, Moment sessionOpened) {
    return switch (ended) {
      case Ended.Drained drained -> Optional.empty();
      case Ended.Failed failed -> Optional.of(failed.error());
      case Ended.GoAway away -> {
        failures = 0;
        if (!drainedOfEverything()) {
          pause(away.after());
        }
        yield Optional.empty();
      }
      case Ended.Broken broken -> broke(broken, sessionOpened);
    };
  }

  private Optional<ServeException> broke(Ended.Broken broken, Moment sessionOpened) {
    if (engine.wasRegistered()) {
      failures = 0;
    }
    LOG.log(System.Logger.Level.INFO, "the responder reconnects: " + broken.reason().describe());
    if (time.now().since(sessionOpened).compareTo(RENEWED_TOKEN_HELD) >= 0) {
      renewed = false;
    }
    if (broken.reason() instanceof Break.Rpc rpc) {
      if (rpc.code() == RpcCode.UNAUTHENTICATED) {
        if (renewed) {
          return Optional.of(ServeException.refused(rpc.code(), rpc.message()));
        }
        renewed = true;
        gateway.renewToken();
      } else if (!rpc.code().isTransient()) {
        return Optional.of(ServeException.refused(rpc.code(), rpc.message()));
      }
    }
    if (!drainedOfEverything()) {
      backoff();
    }
    return Optional.empty();
  }

  private boolean drainedOfEverything() {
    return shutdown.requestedAt().isPresent() && !engine.hasAttempts();
  }

  private void backoff() {
    failures = failures == Integer.MAX_VALUE ? failures : failures + 1;
    pause(gateway.backoff().after(failures));
  }

  /** Waits, until a shutdown is requested if that comes first. */
  private void pause(Duration wait) {
    Moment until = time.now().plus(wait);
    Optional<Moment> deadline = shutdown.deadline();
    if (deadline.isPresent() && deadline.get().compareTo(until) < 0) {
      until = deadline.get();
    }
    boolean shutDownSeen = shutdown.requestedAt().isPresent();
    Timer timer = new Timer(time, mailbox, RECONNECT_BACKOFF);
    timer.at(until);
    try {
      while (true) {
        Event event = mailbox.take();
        if (event instanceof Event.Due due && timer.isCurrent(due)) {
          return;
        }
        if (event instanceof Event.ShutdownRequested && !shutDownSeen) {
          return;
        }
      }
    } finally {
      timer.cancel();
    }
  }

  /**
   * How long one attempt to open a Session may take after {@code unanswered} attempts in a row that
   * no node answered: the first is given up early, each after it waits twice as long, up to the
   * cap.
   */
  static Duration openBound(int unanswered, Bounds bounds) {
    Duration bound = bounds.sessionOpenStart();
    for (int step = 0; step < unanswered; step++) {
      if (bound.compareTo(bounds.sessionOpenCap()) >= 0) {
        break;
      }
      bound = bound.multipliedBy(2);
    }
    return bound.compareTo(bounds.sessionOpenCap()) > 0 ? bounds.sessionOpenCap() : bound;
  }
}
