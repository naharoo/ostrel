package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.TreeMap;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.Predicate;

/**
 * The attempts a responder is running or still owes the node a result for: their handlers, the
 * signals that stop them, the results waiting to be delivered and the progress waiting to be sent.
 *
 * <p>An attempt stays here until the node says it is over, which is later than the handler
 * returning: the node keeps its lease alive through the heartbeats that list it, and an attempt
 * whose result nobody accepted is delivered again.
 *
 * <p>The responder's thread owns this; the only thing a handler's thread touches is the queue its
 * end is put on, which wakes the responder.
 */
final class Attempts {
  static final Duration PROGRESS_GAP = Duration.ofSeconds(1);
  static final Duration RESEND_FLOOR = Duration.ofMillis(100);
  static final Wait HANDLER_DEADLINE = Wait.named("sdk-handler-deadline");

  private static final System.Logger LOG = System.getLogger(Attempts.class.getName());
  private static final int MAX_DOUBLINGS = 20;

  /** What an acknowledgement did to the attempt it was about. */
  enum Acknowledged {
    ACCEPTED,
    REFUSED,
    SEND_AGAIN,
    /** The attempt is none whose result was sent, so nothing changed. */
    UNKNOWN
  }

  /** A progress report an attempt owes the node. */
  record DueProgress(AttemptKey attempt, Progress progress) {}

  /** A stream frame an attempt owes the node. */
  record DueFrame(AttemptKey attempt, Outbound frame) {}

  /** A result an attempt owes the node. */
  record DueResult(AttemptKey attempt, Reported reported) {}

  private enum Phase {
    RUNNING,
    /**
     * The handler returned its cancellation after a deadline only this runtime noticed. The node
     * has not asked the attempt to stop, so an acknowledgement would end the call as an unrequested
     * cancel: the attempt stays in flight, its lease kept alive by the heartbeats, until the node
     * asks it to stop or says it is gone.
     */
    HELD,
    REPORTED
  }

  private enum Delivery {
    /** To be sent at the next opportunity. */
    DUE,
    /** Sent, and not acknowledged yet. */
    AWAITING,
    /**
     * The node asked for it again: sent when its backoff ends, which a heartbeat does not shorten.
     */
    RETRY
  }

  private record Finished(AttemptKey attempt, Object ticket, Handled handled, Throwable panic) {}

  private static final class Attempt {
    private final Object ticket = new Object();
    private final StopSignal stop = new StopSignal();
    private final ProgressSlot progress;
    private volatile boolean forgotten;
    private Moment lastProgressSent;
    private Thread thread;
    private CompletableFuture<Void> deadline;
    private Phase phase = Phase.RUNNING;
    private Reported reported;
    private Delivery delivery;
    private Moment retryDue;
    private boolean cancelAsked;
    private Port port;
    private int resends;

    Attempt(Runnable wake) {
      this.progress = new ProgressSlot(wake);
    }

    void forget() {
      forgotten = true;
      if (deadline != null) {
        deadline.cancel(false);
      }
    }
  }

  private final Map<AttemptKey, Attempt> running = new TreeMap<>();
  private final ConcurrentLinkedQueue<Finished> finished = new ConcurrentLinkedQueue<>();
  private final Time time;
  private final Runnable wake;
  private final AtomicInteger handlersStarted = new AtomicInteger();
  private final AtomicInteger handlersEnded = new AtomicInteger();
  private Duration resendCap = Duration.ofSeconds(10);

  /**
   * @param time the clock the deadlines of handlers and the backoff of results are read from
   * @param wake tells the responder that something happened it must look at
   */
  Attempts(Time time, Runnable wake) {
    this.time = time;
    this.wake = wake;
  }

  boolean isEmpty() {
    return running.isEmpty();
  }

  /**
   * How many handler threads were ever started, which a test compares with the handlers that
   * entered to know that none is still on its way to run.
   */
  int handlersStarted() {
    return handlersStarted.get();
  }

  /** How many handler threads ended and, if they were still wanted, woke the responder. */
  int handlersEnded() {
    return handlersEnded.get();
  }

  /** The attempts the node should hear the responder still holds, by call, branch and number. */
  List<AttemptKey> inFlight() {
    return new ArrayList<>(running.keySet());
  }

  /**
   * Starts the handler of an invocation on a thread of its own, unless the responder already holds
   * that attempt, running or not yet acknowledged.
   *
   * @return whether the attempt was taken
   */
  boolean start(Invoked invoked, HandlerEntry handler) {
    AttemptKey key = invoked.details().attempt();
    if (running.containsKey(key)) {
      return false;
    }
    Optional<StreamKind> kind = invoked.stream().map(StreamStart::kind);
    if (!kind.equals(handler.streamKind())) {
      return reportUnrunnable(key, Failed.WRONG_PATTERN);
    }
    Attempt attempt = new Attempt(wake);
    ByteString request = invoked.payload();
    if (invoked.stream().isPresent()) {
      StreamStart stream = invoked.stream().get();
      Optional<ByteString> first =
          stream.firstItemCarried() ? Optional.of(invoked.payload()) : Optional.empty();
      if (stream.kind() != StreamKind.REQUEST_STREAM) {
        request = ByteString.EMPTY;
      }
      attempt.port = new Port(stream, first, attempt.stop, wake);
    }
    Ctx ctx = new Ctx(invoked.details(), attempt.stop, attempt.progress);
    watchDeadline(attempt, invoked.timeLeft());
    ByteString given = request;
    Port port = attempt.port;
    attempt.thread =
        Thread.ofVirtual()
            .name("ostrel-handler")
            .unstarted(() -> runHandler(key, attempt, handler, ctx, given, port));
    running.put(key, attempt);
    handlersStarted.incrementAndGet();
    attempt.thread.start();
    return true;
  }

  /**
   * A handler is never stopped by force for its deadline: it is told, and decides how to wind down.
   */
  @SuppressWarnings("FutureReturnValueIgnored")
  private void watchDeadline(Attempt attempt, Optional<Duration> left) {
    if (left.isEmpty()) {
      return;
    }
    if (left.get().isZero()) {
      attempt.stop.stopWith(new Cancelled.DeadlinePassed());
      return;
    }
    CompletableFuture<Void> timer = time.timer(HANDLER_DEADLINE, time.now().plus(left.get()));
    attempt.deadline = timer;
    timer.thenRun(() -> attempt.stop.stopWith(new Cancelled.DeadlinePassed()));
  }

  private void runHandler(
      AttemptKey key,
      Attempt attempt,
      HandlerEntry handler,
      Ctx ctx,
      ByteString request,
      Port port) {
    Handled handled = null;
    Throwable panic = null;
    try {
      handled = handler.run(ctx, request, port, port);
    } catch (Throwable failed) {
      panic = failed;
    }
    if (!attempt.forgotten) {
      finished.add(new Finished(key, attempt.ticket, handled, panic));
      wake.run();
    }
    handlersEnded.incrementAndGet();
  }

  /**
   * Records an attempt no handler can run as the failure it is, to be reported like any other
   * result.
   *
   * @return whether the attempt was taken
   */
  boolean reportUnrunnable(AttemptKey key, Failed failed) {
    if (running.containsKey(key)) {
      return false;
    }
    Attempt attempt = new Attempt(wake);
    attempt.phase = Phase.REPORTED;
    attempt.reported = new Reported.Failure(failed);
    attempt.delivery = Delivery.DUE;
    running.put(key, attempt);
    return true;
  }

  private Optional<Port> portOf(AttemptKey key) {
    Attempt attempt = running.get(key);
    if (attempt == null || attempt.port == null) {
      LOG.log(
          System.Logger.Level.DEBUG,
          "a frame of a stream came for an attempt that has no stream: " + key.callId());
      return Optional.empty();
    }
    return Optional.of(attempt.port);
  }

  void streamItem(AttemptKey key, long seq, ByteString payload) {
    portOf(key).ifPresent(port -> port.item(seq, payload));
  }

  void streamCredits(AttemptKey key, int items, long bytes) {
    portOf(key).ifPresent(port -> port.credits(items, bytes));
  }

  void streamHalfClose(AttemptKey key, long seq) {
    portOf(key).ifPresent(port -> port.halfClose(seq));
  }

  /** The stream frames the attempts owe the node, each attempt's in the order they are due. */
  List<DueFrame> takeStreamFrames(int room) {
    List<DueFrame> due = new ArrayList<>();
    for (Map.Entry<AttemptKey, Attempt> each : running.entrySet()) {
      Port port = each.getValue().port;
      int left = room - due.size();
      if (port == null) {
        continue;
      }
      if (left <= 0) {
        break;
      }
      for (Outbound frame : port.takeOutbound(left)) {
        due.add(new DueFrame(each.getKey(), frame));
      }
    }
    return due;
  }

  /**
   * The Session that carried the streams is lost: their handlers are stopped, their channels closed
   * and their attempts forgotten, so that none is resumed or heard of again.
   */
  void abortStreams() {
    List<AttemptKey> streams =
        running.entrySet().stream()
            .filter(each -> each.getValue().port != null)
            .map(Map.Entry::getKey)
            .toList();
    for (AttemptKey key : streams) {
      Attempt attempt = running.remove(key);
      attempt.forget();
      attempt.stop.stopWith(new Cancelled.SessionLost());
    }
  }

  /** Records the end of every handler that finished, which makes its result due. */
  void collectFinished() {
    Finished each;
    while ((each = finished.poll()) != null) {
      end(each);
    }
  }

  private void end(Finished ended) {
    Attempt attempt = running.get(ended.attempt());
    if (attempt == null || !attempt.ticket.equals(ended.ticket())) {
      return;
    }
    Reported reported;
    if (ended.panic() != null) {
      LOG.log(
          System.Logger.Level.ERROR,
          "a handler panicked in the call " + ended.attempt().callId() + ": " + ended.panic(),
          ended.panic());
      reported = new Reported.Failure(Failed.PANICKED);
    } else {
      if (ended.handled() instanceof Handled.Undeclared undeclared) {
        LOG.log(
            System.Logger.Level.ERROR,
            "a handler failed with an error the op does not declare in the call "
                + ended.attempt().callId()
                + ": "
                + undeclared.description());
      }
      reported = Reported.of(ended.handled());
    }
    if (attempt.deadline != null) {
      attempt.deadline.cancel(false);
    }
    if (attempt.phase != Phase.RUNNING) {
      return;
    }
    if (reported instanceof Reported.Stopped
        && !attempt.cancelAsked
        && attempt.stop.why().orElse(null) instanceof Cancelled.DeadlinePassed) {
      attempt.phase = Phase.HELD;
      return;
    }
    report(attempt, reported);
  }

  private static void report(Attempt attempt, Reported reported) {
    attempt.phase = Phase.REPORTED;
    attempt.reported = reported;
    attempt.delivery = Delivery.DUE;
  }

  /** The results to send now, each of which then waits for its acknowledgement. */
  List<DueResult> dueResults() {
    List<DueResult> due = new ArrayList<>();
    for (Map.Entry<AttemptKey, Attempt> each : running.entrySet()) {
      Attempt attempt = each.getValue();
      if (attempt.port != null && attempt.port.hasOutbound()) {
        continue;
      }
      if (attempt.phase == Phase.REPORTED && attempt.delivery == Delivery.DUE) {
        attempt.delivery = Delivery.AWAITING;
        due.add(new DueResult(each.getKey(), attempt.reported));
      }
    }
    return due;
  }

  Acknowledged acknowledged(AttemptKey key, boolean accepted, boolean retry) {
    Attempt attempt = running.get(key);
    if (attempt == null || attempt.phase != Phase.REPORTED) {
      return Acknowledged.UNKNOWN;
    }
    if (!accepted && retry) {
      Moment now = time.now();
      attempt.delivery = Delivery.RETRY;
      attempt.retryDue = now.plus(resendBackoff(attempt.resends));
      attempt.resends++;
      return Acknowledged.SEND_AGAIN;
    }
    attempt.forget();
    running.remove(key);
    return accepted ? Acknowledged.ACCEPTED : Acknowledged.REFUSED;
  }

  /**
   * How long a result the node has asked for again {@code resends} times waits to be sent again:
   * the floor, doubled each time, never longer than the cap.
   */
  private Duration resendBackoff(int resends) {
    Duration wait = RESEND_FLOOR.multipliedBy(1L << Math.min(resends, MAX_DOUBLINGS));
    return wait.compareTo(resendCap) > 0 ? resendCap : wait;
  }

  /**
   * Keeps the backoff of a result the node asks for again within the interval of the Session's
   * heartbeat.
   */
  void resendWithin(Duration cap) {
    this.resendCap = cap;
  }

  /** When the earliest result the node asked for again is due. */
  Optional<Moment> nextRetryDue() {
    return running.values().stream()
        .filter(each -> each.phase == Phase.REPORTED && each.delivery == Delivery.RETRY)
        .map(each -> each.retryDue)
        .min(Moment::compareTo);
  }

  /** Makes due the results the node asked for again whose backoff has passed. */
  void retryDue(Moment now) {
    for (Attempt each : running.values()) {
      if (each.phase == Phase.REPORTED
          && each.delivery == Delivery.RETRY
          && each.retryDue.compareTo(now) <= 0) {
        each.delivery = Delivery.DUE;
      }
    }
  }

  /** Makes due every result the node did not accept yet, for a node that never saw them. */
  void resendAll() {
    for (Attempt each : running.values()) {
      if (each.phase == Phase.REPORTED) {
        each.delivery = Delivery.DUE;
        each.resends = 0;
      }
    }
  }

  /**
   * Tells the handler of an attempt why it is being stopped. The first reason is the one it keeps,
   * but a cancel the node asked for is remembered whichever came first, and releases a cancellation
   * the handler already returned and the attempt held.
   */
  void stop(AttemptKey key, Cancelled why) {
    Attempt attempt = running.get(key);
    if (attempt == null) {
      return;
    }
    if (why instanceof Cancelled.Requested || why instanceof Cancelled.StreamEnded) {
      attempt.cancelAsked = true;
      if (attempt.phase == Phase.HELD) {
        report(attempt, new Reported.Stopped());
      }
    }
    attempt.stop.stopWith(why);
  }

  /**
   * The node holds the attempt no more: its handler is told, its result is never sent and its
   * credit is free at once, whether or not the handler has stopped.
   */
  void gone(AttemptKey key) {
    Attempt attempt = running.remove(key);
    if (attempt == null) {
      return;
    }
    attempt.forget();
    attempt.stop.stopWith(new Cancelled.Gone());
  }

  /**
   * The drain timeout passed for the attempts {@code owned} selects: every handler of theirs still
   * running is stopped for good, its thread interrupted, and its attempt reported as failed.
   */
  void stopForDrain(Predicate<AttemptKey> owned) {
    collectFinished();
    for (Map.Entry<AttemptKey, Attempt> each : running.entrySet()) {
      Attempt attempt = each.getValue();
      if ((attempt.phase == Phase.RUNNING || attempt.phase == Phase.HELD)
          && owned.test(each.getKey())) {
        attempt.stop.stopWith(new Cancelled.DrainTimeout());
        report(attempt, new Reported.Failure(Failed.DRAIN_TIMEOUT));
        if (attempt.deadline != null) {
          attempt.deadline.cancel(false);
        }
        if (attempt.thread != null) {
          attempt.thread.interrupt();
        }
      }
    }
  }

  /**
   * The progress to send now: at most one report per attempt, and only when the attempt's last was
   * sent a gap ago.
   */
  List<DueProgress> dueProgress(Moment now) {
    List<DueProgress> due = new ArrayList<>();
    for (Map.Entry<AttemptKey, Attempt> each : running.entrySet()) {
      Attempt attempt = each.getValue();
      boolean allowed =
          attempt.lastProgressSent == null
              || now.since(attempt.lastProgressSent).compareTo(PROGRESS_GAP) >= 0;
      if (attempt.phase == Phase.RUNNING && allowed) {
        Optional<Progress> progress = attempt.progress.take();
        if (progress.isPresent()) {
          attempt.lastProgressSent = now;
          due.add(new DueProgress(each.getKey(), progress.get()));
        }
      }
    }
    return due;
  }

  /** When the earliest report that is waiting may be sent. */
  Optional<Moment> nextProgressDue(Moment now) {
    return running.values().stream()
        .filter(each -> each.phase == Phase.RUNNING && each.progress.isWaiting())
        .map(each -> each.lastProgressSent == null ? now : each.lastProgressSent.plus(PROGRESS_GAP))
        .min(Moment::compareTo);
  }
}
