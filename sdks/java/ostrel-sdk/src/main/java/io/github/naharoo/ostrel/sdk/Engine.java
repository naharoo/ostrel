package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.Resume;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.OptionalInt;
import java.util.concurrent.CompletableFuture;

/**
 * The responder: what outlives any one Session, and the Session itself. One actor thread runs it:
 * everything that happens arrives as an {@link Event} in the {@link Mailbox}, and nothing else
 * touches its state.
 */
final class Engine {
  /** How long a Session waits for the node to take what it wrote before a drain returns. */
  static final Duration SETTLE = Duration.ofSeconds(2);

  static final Wait SESSION_WELCOME = Wait.named("sdk-session-welcome");
  static final Wait SESSION_REGISTERED = Wait.named("sdk-session-registered");
  static final Wait SESSION_HEARTBEAT = Wait.named("sdk-session-heartbeat");
  static final Wait SESSION_DRAIN = Wait.named("sdk-session-drain");
  static final Wait SESSION_SETTLE = Wait.named("sdk-session-settle");
  static final Wait SESSION_PROGRESS = Wait.named("sdk-session-progress");
  static final Wait SESSION_RESULT_RETRY = Wait.named("sdk-session-result-retry");

  private static final System.Logger LOG = System.getLogger(Engine.class.getName());

  /** What a Session is opened with: the {@code Hello}, and whether it asks the node to resume. */
  record Opening(SessionClientFrame hello, boolean resuming) {}

  /** The client's current access token, fetched when the held one is past its renewal point. */
  @FunctionalInterface
  interface Tokens {
    AccessToken current() throws TokenException;
  }

  private static final class EndSession extends RuntimeException {
    private static final long serialVersionUID = 1L;

    private final transient Ended ended;

    EndSession(Ended ended) {
      super(null, null, false, false);
      this.ended = ended;
    }
  }

  private static final class Draining {
    private final List<Registrations.Deadline> pending;
    private final List<Integer> expired = new ArrayList<>();
    private boolean drained;

    Draining(List<Registrations.Deadline> pending) {
      this.pending = new ArrayList<>(pending);
    }

    Optional<Moment> nextDue() {
      return pending.stream().map(Registrations.Deadline::due).min(Moment::compareTo);
    }

    void expire(Moment now) {
      pending.removeIf(deadline -> {
        boolean due = deadline.due().compareTo(now) <= 0;
        if (due) {
          expired.add(deadline.index());
        }
        return due;
      });
    }
  }

  /** What one open Session knows that the responder does not keep. */
  private static final class Live {
    private final SessionLink link;
    private final Welcomed welcomed;
    private Draining draining;
    private Moment lastHeard;

    Live(SessionLink link, Welcomed welcomed, Moment lastHeard) {
      this.link = link;
      this.welcomed = welcomed;
      this.lastHeard = lastHeard;
    }

    void send(SessionClientFrame frame) {
      link.send(frame);
    }

    boolean nodeDoneSending() {
      return draining != null && (draining.drained || !welcomed.acknowledgesDrain());
    }
  }

  /** A timer that is set again only when the moment it is wanted at changed. */
  private static final class Rearmed {
    private final Timer timer;
    private Optional<Moment> at = Optional.empty();

    Rearmed(Timer timer) {
      this.timer = timer;
    }

    void at(Optional<Moment> wanted) {
      if (wanted.equals(at)) {
        return;
      }
      at = wanted;
      if (wanted.isPresent()) {
        timer.at(wanted.get());
      } else {
        timer.cancel();
      }
    }
  }

  private final Time time;
  private final Mailbox mailbox;
  private final Tokens tokens;
  private final Registrations registrations;
  private final Attempts attempts;
  private final CompletableFuture<Void> ready;
  private String previousSessionId;
  private boolean previousResumable;
  private boolean registeredInLastSession;
  private boolean readyOwed;
  private final List<Timer> sessionTimers = new ArrayList<>();

  Engine(
      Time time,
      Mailbox mailbox,
      Tokens tokens,
      Registrations registrations,
      Attempts attempts,
      CompletableFuture<Void> ready) {
    this.time = time;
    this.mailbox = mailbox;
    this.tokens = tokens;
    this.registrations = registrations;
    this.attempts = attempts;
    this.ready = ready;
  }

  Registrations registrations() {
    return registrations;
  }

  Attempts attempts() {
    return attempts;
  }

  boolean hasAttempts() {
    return !attempts.isEmpty();
  }

  /**
   * Whether the last Session got as far as holding every registration, which is what a failure to
   * open the next one is counted from.
   */
  boolean wasRegistered() {
    return registeredInLastSession;
  }

  /**
   * The responder ended, which a program still waiting for it to be registered is told, with why.
   */
  void notReady(Optional<ServeException> ended) {
    ready.completeExceptionally(ended.orElseGet(ServeException::stoppedBeforeReady));
  }

  /** The responder crashed, which a program still waiting for it to be registered is told. */
  void crashed(Throwable crash) {
    ready.completeExceptionally(crash);
  }

  /** What the next Session is opened with. */
  Opening opening() {
    Optional<Resume> resume = resume();
    return new Opening(SessionHandshake.hello(resume), resume.isPresent());
  }

  /**
   * What reconnecting names to resume, once a node listed the capability and the responder holds a
   * registration.
   */
  private Optional<Resume> resume() {
    if (previousSessionId == null || !previousResumable) {
      return Optional.empty();
    }
    List<io.github.naharoo.ostrel.sdk.wire.Register> resumed = registrations.resumed();
    if (resumed.isEmpty()) {
      return Optional.empty();
    }
    Resume.Builder resume =
        Resume.newBuilder().setPreviousSessionId(previousSessionId).addAllRegistrations(resumed);
    for (AttemptKey attempt : attempts.inFlight()) {
      resume.addInFlight(attempt.toWire());
    }
    return Optional.of(resume.build());
  }

  /**
   * Serves one Session on the link until it ends.
   *
   * @param welcomeBound how long the node may take to send its Welcome
   */
  Ended serveSession(SessionLink link, boolean resuming, Duration welcomeBound, Shutdown shutdown) {
    registeredInLastSession = false;
    readyOwed = false;
    Object session = new Object();
    try {
      return carry(link, session, resuming, welcomeBound, shutdown);
    } finally {
      attempts.abortStreams();
      sessionTimers.forEach(Timer::cancel);
      sessionTimers.clear();
      link.cancel();
    }
  }

  private Ended carry(
      SessionLink link,
      Object session,
      boolean resuming,
      Duration welcomeBound,
      Shutdown shutdown) {
    try {
      Welcomed welcomed = awaitWelcome(link, session, welcomeBound);
      requestNext(link, session);
      Live live = new Live(link, welcomed, time.now());
      begin(live);
      exchange(live, session, resuming, shutdown);
      throw new IllegalStateException("an exchange ends by ending the session");
    } catch (EndSession end) {
      if (end.ended instanceof Ended.Drained) {
        settle(link, session);
      }
      return end.ended;
    }
  }

  private Timer sessionTimer(Wait wait) {
    Timer timer = new Timer(time, mailbox, wait);
    sessionTimers.add(timer);
    return timer;
  }

  @SuppressWarnings("FutureReturnValueIgnored")
  private void requestNext(SessionLink link, Object session) {
    link.next()
        .whenComplete((event, failure) ->
            mailbox.post(
                new Event.Frame(
                    session,
                    failure == null
                        ? event
                        : new StreamEvent.End<>(
                            new RpcStatus(
                                RpcCode.INTERNAL, String.valueOf(failure), false, false)))));
  }

  private static Ended broken(StreamEvent.End<SessionServerFrame> end) {
    RpcStatus status = end.status();
    return new Ended.Broken(
        status.code() == RpcCode.OK
            ? new Break.Closed()
            : new Break.Rpc(status.code(), status.message()));
  }

  private Welcomed awaitWelcome(SessionLink link, Object session, Duration bound) {
    Timer timer = sessionTimer(SESSION_WELCOME);
    timer.at(time.now().plus(bound));
    requestNext(link, session);
    while (true) {
      Event event = mailbox.take();
      if (event instanceof Event.Frame frame && frame.session().equals(session)) {
        if (frame.event() instanceof StreamEvent.End<SessionServerFrame> end) {
          throw new EndSession(broken(end));
        }
        timer.cancel();
        try {
          return Welcomed.of(((StreamEvent.Frame<SessionServerFrame>) frame.event()).frame());
        } catch (SessionViolation violation) {
          throw new EndSession(new Ended.Failed(ServeException.violated(violation)));
        }
      }
      if (event instanceof Event.Due due && timer.isCurrent(due)) {
        throw new EndSession(new Ended.Broken(new Break.NoWelcome(bound)));
      }
    }
  }

  /**
   * What a welcomed Session starts with: the node's view of the attempts, no credits, and a
   * registration for each one the node does not re-bind.
   */
  private void begin(Live live) {
    Welcomed welcomed = live.welcomed;
    if (welcomed.deprecated()) {
      LOG.log(System.Logger.Level.WARNING, "the node serves this sdk release only as deprecated");
    }
    previousSessionId = welcomed.sessionId();
    previousResumable = welcomed.resumes();
    registrations.newSession();
    for (Welcomed.Attempt gone : welcomed.gone()) {
      attempts.gone(new AttemptKey(gone.callId(), gone.branch(), gone.attempt()));
    }
  }

  private void exchange(Live live, Object session, boolean resuming, Shutdown shutdown) {
    Welcomed welcomed = live.welcomed;
    List<io.github.naharoo.ostrel.sdk.wire.Register> registers =
        resuming && welcomed.resumes()
            ? registrations.unboundRegisters()
            : registrations.freshRegisters();
    for (io.github.naharoo.ostrel.sdk.wire.Register register : registers) {
      live.send(SessionFrames.register(register));
    }
    Timer registeredTimer = sessionTimer(SESSION_REGISTERED);
    registeredTimer.at(time.now().plus(welcomed.leaseTtl()));
    Timer beatTimer = sessionTimer(SESSION_HEARTBEAT);
    Ticker beat = new Ticker(time, beatTimer, welcomed.heartbeatInterval());
    beat.start(time.now().plus(welcomed.heartbeatInterval()));
    Timer drainTimer = sessionTimer(SESSION_DRAIN);
    Rearmed progressDue = new Rearmed(sessionTimer(SESSION_PROGRESS));
    Rearmed retryDue = new Rearmed(sessionTimer(SESSION_RESULT_RETRY));
    attempts.resendWithin(welcomed.heartbeatInterval());
    boolean firstBeatOwed = resuming;
    AccessToken authenticatedWith = currentTokenOrNull();
    Object renewal = null;
    while (true) {
      if (live.draining == null && shutdown.requestedAt().isPresent()) {
        live.send(SessionFrames.drain());
        live.draining =
            new Draining(registrations.drainDeadlines(shutdown.requestedAt().orElseThrow()));
        live.draining.nextDue().ifPresent(drainTimer::at);
      }
      attempts.collectFinished();
      attempts.retryDue(time.now());
      flush(live);
      if (readyOwed) {
        readyOwed = false;
        ready.complete(null);
      }
      if (firstBeatOwed && registrations.allConfirmed()) {
        firstBeatOwed = false;
        beat(live);
        beat.reset();
      }
      if (live.nodeDoneSending() && attempts.isEmpty()) {
        throw new EndSession(finish(live));
      }
      progressDue.at(
          registrations.allConfirmed() ? attempts.nextProgressDue(time.now()) : Optional.empty());
      retryDue.at(attempts.nextRetryDue());
      Event event = mailbox.take();
      if (event instanceof Event.Frame frame) {
        if (!frame.session().equals(session)) {
          continue;
        }
        if (frame.event() instanceof StreamEvent.End<SessionServerFrame> end) {
          throw new EndSession(broken(end));
        }
        live.lastHeard = time.now();
        Served served;
        try {
          served = Served.of(((StreamEvent.Frame<SessionServerFrame>) frame.event()).frame());
        } catch (SessionViolation violation) {
          throw new EndSession(new Ended.Failed(ServeException.violated(violation)));
        }
        handle(served, live, registeredTimer);
        requestNext(live.link, session);
      } else if (event instanceof Event.Due due) {
        if (beatTimer.isCurrent(due)) {
          beat.ticked();
          beat(live);
          if (renewal == null) {
            renewal = startRenewal();
          }
        } else if (registeredTimer.isCurrent(due)) {
          throw new EndSession(
              new Ended.Broken(new Break.NoRegistered(unconfirmedGroups(), welcomed.leaseTtl())));
        } else if (drainTimer.isCurrent(due)) {
          drainExpired(live, drainTimer);
        }
      } else if (event instanceof Event.TokenFetched fetched && fetched.ticket().equals(renewal)) {
        renewal = null;
        authenticatedWith = reauthenticate(fetched.token(), live, authenticatedWith);
      }
    }
  }

  private AccessToken currentTokenOrNull() {
    try {
      return tokens.current();
    } catch (TokenException noToken) {
      return null;
    }
  }

  private Object startRenewal() {
    Object ticket = new Object();
    Thread.ofVirtual()
        .name("ostrel-token")
        .start(() -> {
          Optional<AccessToken> token;
          try {
            token = Optional.of(tokens.current());
          } catch (TokenException noToken) {
            LOG.log(
                System.Logger.Level.WARNING,
                "the session could not be re-authenticated: " + noToken.getMessage());
            token = Optional.empty();
          }
          mailbox.post(new Event.TokenFetched(ticket, token));
        });
    return ticket;
  }

  /** Tells the node of a token the client renewed since the Session was authenticated. */
  private AccessToken reauthenticate(
      Optional<AccessToken> token, Live live, AccessToken authenticatedWith) {
    if (token.isPresent() && !token.get().equals(authenticatedWith)) {
      live.send(SessionFrames.reauth(token.get()));
      return token.get();
    }
    return authenticatedWith;
  }

  private String unconfirmedGroups() {
    List<String> groups = new ArrayList<>();
    for (int index = 0; index < registrations.size(); index++) {
      if (!registrations.confirmedIndices().contains(index)) {
        registrations.group(index).ifPresent(group -> groups.add(group.value()));
      }
    }
    return (groups.size() == 1 ? "the group " : "the groups ") + String.join(", ", groups);
  }

  /**
   * Writes what is due: the items of streams, results, then the credits each registration's
   * capacity leaves free, then progress. Nothing is written until the node holds every
   * registration.
   */
  private void flush(Live live) {
    if (!registrations.allConfirmed()) {
      return;
    }
    for (Attempts.DueFrame due : attempts.takeStreamFrames(Integer.MAX_VALUE)) {
      live.send(
          switch (due.frame()) {
            case Outbound.Item item ->
                SessionFrames.streamItem(due.attempt(), item.seq(), item.payload());
            case Outbound.Credits credits ->
                SessionFrames.streamCredits(due.attempt(), credits.items(), credits.bytes());
          });
    }
    for (Attempts.DueResult due : attempts.dueResults()) {
      live.send(SessionFrames.result(due.attempt(), due.reported()));
    }
    if (live.draining == null) {
      for (Registrations.Grant grant : registrations.grants(attempts.inFlight())) {
        live.send(SessionFrames.grant(grant.regId(), grant.credits()));
      }
    }
    for (Attempts.DueProgress due : attempts.dueProgress(time.now())) {
      if (live.welcomed.takesProgress()) {
        live.send(SessionFrames.progressHeartbeat(due.attempt(), due.progress()));
      }
    }
  }

  /** The end of a drain: every registration is given up and the Session closed. */
  private Ended finish(Live live) {
    for (RegId regId : registrations.regIds()) {
      live.send(SessionFrames.deregister(regId));
    }
    return new Ended.Drained();
  }

  /**
   * The registrations whose drain timeout came have their handlers stopped. The Session ends once
   * no attempt is left that a registration still waiting for its handlers owns and the node is done
   * sending invocations, or when the longest drain timeout comes, whatever the node said.
   */
  private void drainExpired(Live live, Timer drainTimer) {
    Draining draining = live.draining;
    draining.expire(time.now());
    boolean everyoneExpired = draining.pending.isEmpty();
    List<Integer> expired = List.copyOf(draining.expired);
    attempts.stopForDrain(attempt -> everyoneExpired || registrations.ownedBy(expired, attempt));
    flush(live);
    boolean waiting =
        attempts.inFlight().stream()
            .anyMatch(attempt -> !registrations.ownedBy(draining.expired, attempt));
    if (everyoneExpired || (!waiting && live.nodeDoneSending())) {
      throw new EndSession(finish(live));
    }
    draining.nextDue().ifPresent(drainTimer::at);
  }

  private void beat(Live live) {
    Duration silent = time.now().since(live.lastHeard);
    if (silent.compareTo(live.welcomed.leaseTtl()) >= 0) {
      throw new EndSession(new Ended.Broken(new Break.Silent(silent)));
    }
    live.send(SessionFrames.heartbeat(attempts.inFlight()));
  }

  private void handle(Served served, Live live, Timer registeredTimer) {
    switch (served) {
      case Served.Welcome welcome ->
          throw new EndSession(
              new Ended.Failed(
                  ServeException.violated(
                      new SessionViolation(
                          SessionViolation.Kind.WELCOME_TWICE,
                          "the node welcomed the session twice"))));
      case Served.Registered registered ->
          registered(registered.regRef(), registered.regId(), registeredTimer);
      case Served.RegisterFailed failed -> throw new EndSession(refused(live, failed));
      case Served.HeartbeatAck ack -> acked(ack);
      case Served.ReAuthed reauthed ->
          LOG.log(System.Logger.Level.DEBUG, "the node renewed the session's authentication");
      case Served.GoAway away ->
          throw new EndSession(new Ended.GoAway(away.reconnectAfter().orElse(Duration.ZERO)));
      case Served.Drained drained -> {
        if (live.draining == null) {
          throw new EndSession(
              new Ended.Failed(
                  ServeException.violated(
                      new SessionViolation(
                          SessionViolation.Kind.UNEXPECTED_FRAME,
                          "the session carried DRAINED, which a responder that asked no drain never"
                              + " receives"))));
        }
        live.draining.drained = true;
      }
      case Served.Invocation invocation -> invoked(invocation.invoked());
      case Served.Unreadable unreadable -> unreadable(unreadable.invocation());
      case Served.ResultAck ack -> resultAcked(ack);
      case Served.Cancel cancel ->
          attempts.stop(cancel.attempt(), new Cancelled.Requested(cancel.reason()));
      case Served.StreamItem item ->
          attempts.streamItem(item.attempt(), item.seq(), item.payload());
      case Served.StreamCredits credits ->
          attempts.streamCredits(credits.attempt(), credits.items(), credits.bytes());
      case Served.StreamHalfClose halfClose ->
          attempts.streamHalfClose(halfClose.attempt(), halfClose.seq());
      case Served.StreamEnd end ->
          attempts.stop(end.attempt(), new Cancelled.StreamEnded(end.code(), end.detailCode()));
    }
  }

  /** An invocation: a credit of the registration it names is used and its handler is started. */
  private void invoked(Invoked invoked) {
    AttemptKey attempt = invoked.details().attempt();
    OptionalInt charged = charge(Optional.of(invoked.regId()), attempt);
    boolean taken;
    if (charged.isEmpty()) {
      taken = attempts.reportUnrunnable(attempt, Failed.UNKNOWN_REGISTRATION);
    } else {
      Optional<HandlerEntry> handler = registrations.handler(charged.getAsInt(), invoked.op());
      taken =
          handler.isPresent()
              ? attempts.start(invoked, handler.get())
              : attempts.reportUnrunnable(attempt, Failed.NO_HANDLER);
    }
    if (!taken) {
      LOG.log(
          System.Logger.Level.WARNING,
          "an invocation was ignored: the attempt "
              + attempt.callId()
              + "/"
              + attempt.branch()
              + "/"
              + attempt.attempt()
              + " is already running");
    }
  }

  private void unreadable(UnreadableInvocation unreadable) {
    OptionalInt charged = charge(unreadable.regId(), unreadable.attempt().orElse(null));
    if (unreadable.attempt().isEmpty()) {
      LOG.log(System.Logger.Level.WARNING, "an invocation was dropped: " + unreadable.message());
      return;
    }
    Failed failed =
        charged.isEmpty() && unreadable.regId().isPresent()
            ? Failed.UNKNOWN_REGISTRATION
            : Failed.UNREADABLE_INVOCATION;
    if (!attempts.reportUnrunnable(unreadable.attempt().get(), failed)) {
      LOG.log(
          System.Logger.Level.WARNING, "an invocation was ignored: the attempt is already running");
    }
  }

  /**
   * The registration an invocation used a credit of, or none when it names one the responder does
   * not hold or none among several; an invocation the node sent without a credit ends the Session.
   */
  private OptionalInt charge(Optional<RegId> regId, AttemptKey attempt) {
    try {
      return OptionalInt.of(registrations.charge(regId, Optional.ofNullable(attempt)));
    } catch (ChargeException refused) {
      return switch (refused.kind()) {
        case UNKNOWN -> {
          LOG.log(
              System.Logger.Level.WARNING,
              "an invocation names a registration this responder does not hold: "
                  + refused.regId());
          yield OptionalInt.empty();
        }
        case UNROUTABLE -> OptionalInt.empty();
        case UNREQUESTED ->
            throw new EndSession(new Ended.Failed(ServeException.violated(refused.violation())));
      };
    }
  }

  private void resultAcked(Served.ResultAck ack) {
    switch (attempts.acknowledged(ack.attempt(), ack.accepted(), ack.retry())) {
      case REFUSED ->
          LOG.log(
              System.Logger.Level.INFO,
              "the node refused the result of an attempt for good: " + ack.attempt().callId());
      case UNKNOWN ->
          LOG.log(
              System.Logger.Level.DEBUG,
              "the node answered a result this responder holds none of: " + ack.attempt().callId());
      case ACCEPTED, SEND_AGAIN -> {}
    }
  }

  /** The node holds a registration: once it holds every one the responder is ready. */
  private void registered(String regRef, RegId regId, Timer registeredTimer) {
    boolean heldEveryRegistration = registrations.allConfirmed();
    OptionalInt index = registrations.confirm(regRef, regId);
    if (index.isEmpty()) {
      LOG.log(
          System.Logger.Level.DEBUG,
          "the node registered `" + regRef + "`, which this responder never asked for");
      return;
    }
    LOG.log(
        System.Logger.Level.INFO,
        "the responder is registered: group "
            + registrations.group(index.getAsInt()).orElseThrow()
            + ", "
            + regId);
    if (!heldEveryRegistration && registrations.allConfirmed()) {
      registeredInLastSession = true;
      attempts.resendAll();
      registeredTimer.cancel();
      readyOwed = true;
    }
  }

  /**
   * A registration the node refused ends the responder, and the ones it accepted are given up, so
   * that a responder never serves fewer ops than its program asked for.
   */
  private Ended refused(Live live, Served.RegisterFailed failed) {
    for (RegId regId : registrations.confirmedIds()) {
      live.send(SessionFrames.deregister(regId));
    }
    Optional<Registrations.Refused> which = registrations.refused(failed.regRef());
    if (which.isPresent() && registrations.size() > 1) {
      return new Ended.Failed(
          ServeException.oneRegistrationRefused(which.get(), failed.reason(), failed.violations()));
    }
    return new Ended.Failed(
        ServeException.registrationRefused(failed.reason(), failed.violations()));
  }

  private void acked(Served.HeartbeatAck ack) {
    for (Served.RegLive state : ack.registrations()) {
      if (!state.live() && registrations.holds(state.regId())) {
        throw new EndSession(new Ended.Broken(new Break.RegistrationLost()));
      }
    }
    for (Served.AttemptReport report : ack.attempts()) {
      switch (report.status()) {
        case RUNNING -> {}
        case CANCEL_REQUESTED ->
            attempts.stop(report.attempt(), new Cancelled.Requested(report.cancelReason()));
        case GONE -> attempts.gone(report.attempt());
      }
    }
  }

  /**
   * Closes what the responder writes and waits for the node to end its side, so that the last
   * frames the responder wrote, the deregistrations, are on the wire when the responder returns: a
   * stream dropped at once is cancelled with whatever it still holds.
   */
  private void settle(SessionLink link, Object session) {
    link.halfClose();
    Timer settle = sessionTimer(SESSION_SETTLE);
    settle.at(time.now().plus(SETTLE));
    while (true) {
      Event event = mailbox.take();
      if (event instanceof Event.Frame frame && frame.session().equals(session)) {
        if (frame.event() instanceof StreamEvent.End<SessionServerFrame>) {
          return;
        }
        requestNext(link, session);
      } else if (event instanceof Event.Due due && settle.isCurrent(due)) {
        return;
      }
    }
  }
}
