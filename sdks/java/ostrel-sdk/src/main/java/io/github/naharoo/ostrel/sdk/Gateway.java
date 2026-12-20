package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.GetCallRequest;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import java.time.Duration;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.function.Function;

/**
 * The gateway listener a client reaches, and the rules every rpc on it follows: the token each
 * carries, how long a node that answers nothing is waited for, and when a request is sent again.
 */
final class Gateway {
  /**
   * The bound of a first {@code Invoke}, {@code Cancel} or {@code GetCall} a node accepts and does
   * not answer.
   */
  static final Wait RPC_ATTEMPT = Wait.named("sdk-rpc-attempt");

  /** What the opening of a Session waits for the node's answer under. */
  static final Wait SESSION_OPEN = Wait.named("sdk-session-open");

  private static final int READ_ASKINGS = 3;

  private final Rpcs rpcs;
  private final ClientTokens tokens;
  private final Backoff backoff;
  private final Time time;
  private final Bounds bounds;

  Gateway(Rpcs rpcs, ClientTokens tokens, Backoff backoff, Time time, Bounds bounds) {
    this.rpcs = rpcs;
    this.tokens = tokens;
    this.backoff = backoff;
    this.time = time;
    this.bounds = bounds;
  }

  Time time() {
    return time;
  }

  Bounds bounds() {
    return bounds;
  }

  Backoff backoff() {
    return backoff;
  }

  /** Fetches the client's first access token, so a refused credential is learned before a call. */
  void authenticate() throws TokenException {
    tokens.token();
  }

  /** The access token the client holds now, fetched when the held one is past its renewal point. */
  AccessToken currentToken() throws TokenException {
    return tokens.token();
  }

  /** Fetches the token if the client holds none that is current, ahead of a bounded rpc. */
  void holdToken() throws RpcFailed {
    token();
  }

  /** Drops the held token: the gateway refusing it is the one reason to renew a fresh one. */
  void renewToken() {
    tokens.renew();
  }

  /** Gives up the connection the rpcs share if it is {@code failed}. */
  void abandonConnection(Optional<Generation> failed) {
    rpcs.abandon(failed);
  }

  /** The same rpc on the gateway as {@link Rpcs#abandon}, for a caller that gives its stream up. */
  void abandon(Generation generation) {
    rpcs.abandon(Optional.of(generation));
  }

  /**
   * Opens the call's {@code Invoke} stream. A request proved never written is sent once more on a
   * connection of its own, while the call's own deadline leaves room, with the header it had less
   * the time already spent; any other failure ends the rpc as it is.
   */
  Conversation invoke(CallHeader header, Following following) throws RpcFailed {
    Moment started = time.now();
    Renewal renewed = new Renewal();
    try {
      return invokeBounded(header, following, Link.SHARED, renewed);
    } catch (AttemptFailed first) {
      if (first.status == null || !first.status.provesNeverWritten()) {
        throw first.failed();
      }
      Optional<CallHeader> left = withTimeLeft(header, time.now().since(started));
      if (left.isEmpty()) {
        throw renewed.answeredUnauthenticated() ? first.failed() : first.unwritten();
      }
      try {
        return invokeBounded(left.get(), following, Link.FRESH, renewed);
      } catch (AttemptFailed second) {
        throw second.status != null
                && second.status.provesNeverWritten()
                && !renewed.answeredUnauthenticated()
            ? second.unwritten()
            : second.failed();
      }
    }
  }

  /**
   * Opens the {@code Invoke} stream of a streaming call. It is sent once: a streaming call is never
   * submitted again, so a request proved never written is not sent a second time and is not
   * reported as one that never ran.
   */
  Conversation invokeStreaming(CallHeader header) throws RpcFailed {
    try {
      token();
      return askedWithin(
          RPC_ATTEMPT,
          boundBy(header),
          token -> rpcs.invokeStreaming(header, token),
          new Renewal());
    } catch (AttemptFailed failed) {
      throw failed.failed();
    }
  }

  /**
   * Opens the {@code Session} of a responder with its {@code Hello}, waiting {@code bound} for the
   * node to answer the rpc.
   */
  SessionLink session(SessionClientFrame hello, Duration bound) throws RpcFailed {
    try {
      token();
      return askedWithin(
          SESSION_OPEN, bound, token -> widen(rpcs.session(hello, token)), new Renewal());
    } catch (AttemptFailed failed) {
      throw failed.failed();
    }
  }

  private static Asking<SessionLink> widen(Asking<? extends SessionLink> asking) {
    return new Asking<>(
        asking.answer().thenApply(link -> link), asking.connected(), asking.generation());
  }

  /** Opens an {@code Attach} stream on the call the header names. */
  Conversation attach(AttachHeader header, Following following) throws RpcFailed {
    return attach(header, following, RPC_ATTEMPT);
  }

  /**
   * Opens an {@code Attach} stream, giving a node that answers nothing up at the bound of an
   * attempt, which {@code wait} names.
   */
  Conversation attach(AttachHeader header, Following following, Wait wait) throws RpcFailed {
    try {
      token();
      return askedWithin(
          wait, bounds.attempt(), token -> rpcs.attach(header, token, following), new Renewal());
    } catch (AttemptFailed failed) {
      throw failed.failed();
    }
  }

  /** Asks that the call the request selects stop, and answers where it stands afterwards. */
  CallSnapshot cancel(CancelRequest request) throws RpcFailed {
    return snapshot(readBounded(token -> rpcs.cancel(request, token)));
  }

  /** Where the call the request names stands. */
  CallSnapshot callStatus(GetCallRequest request) throws RpcFailed {
    return snapshot(readBounded(token -> rpcs.callStatus(request, token)));
  }

  private static CallSnapshot snapshot(CallStatus status) throws RpcFailed {
    Either<CallSnapshot, ProtocolViolation> snapshot = CallSnapshot.of(status);
    if (snapshot instanceof Either.Right<CallSnapshot, ProtocolViolation> broken) {
      throw RpcFailed.violated(broken.value());
    }
    return ((Either.Left<CallSnapshot, ProtocolViolation>) snapshot).value();
  }

  private Conversation invokeBounded(
      CallHeader header, Following following, Link link, Renewal renewed) throws AttemptFailed {
    try {
      token();
    } catch (RpcFailed noToken) {
      throw AttemptFailed.noToken(noToken);
    }
    return askedWithin(
        RPC_ATTEMPT,
        boundBy(header),
        token -> rpcs.invoke(header, token, following, link),
        renewed);
  }

  /**
   * An rpc that is safe to ask again (a read, and a cancel, which is idempotent): each asking is
   * given up when a node that accepted the connection has not answered within the attempt bound,
   * and the next is made on a connection of its own, three in all, after which no node answered.
   */
  private <T> T readBounded(Function<AccessToken, Asking<T>> start) throws RpcFailed {
    token();
    Renewal renewed = new Renewal();
    try {
      for (int asking = 0; asking < READ_ASKINGS; asking++) {
        try {
          return askedWithin(RPC_ATTEMPT, bounds.attempt(), start, renewed);
        } catch (AttemptFailed failed) {
          if (!failed.silent) {
            throw failed;
          }
        }
      }
    } catch (AttemptFailed failed) {
      throw failed.failed();
    }
    throw RpcFailed.noNodeAnswered();
  }

  /**
   * One asking of an rpc, given up when no node answers it within {@code bound}, counted from the
   * moment the rpc has a connection to be sent on: a node that does not accept the connection is
   * the connection attempt's to bound, which proves the request was never written. A token the
   * gateway refused is renewed before the asking is made again, once.
   */
  private <T> T askedWithin(
      Wait wait, Duration bound, Function<AccessToken, Asking<T>> start, Renewal renewed)
      throws AttemptFailed {
    while (true) {
      AccessToken token;
      try {
        token = tokens.token();
      } catch (TokenException noToken) {
        throw AttemptFailed.noToken(RpcFailed.noToken(noToken));
      }
      Asking<T> asking = start.apply(token);
      try {
        return await(wait, bound, asking);
      } catch (RpcStatusException refused) {
        RpcStatus status = refused.status();
        if (status.code() == RpcCode.UNAUTHENTICATED && renewed.take()) {
          tokens.renew();
          continue;
        }
        throw AttemptFailed.refused(status);
      } catch (Time.Elapsed silent) {
        rpcs.abandon(Optional.of(asking.generation()));
        asking.answer().cancel(true);
        throw AttemptFailed.silent();
      }
    }
  }

  private <T> T await(Wait wait, Duration bound, Asking<T> asking) throws RpcStatusException {
    try {
      CompletableFuture.anyOf(asking.connected(), asking.answer()).get();
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw new Time.Interrupted(wait);
    } catch (ExecutionException answerFailed) {
      // The answer itself carries the failure below.
    }
    try {
      return time.within(wait, bound, asking.answer());
    } catch (ExecutionException failed) {
      if (failed.getCause() instanceof RpcStatusException status) {
        throw status;
      }
      throw new IllegalStateException(failed.getCause());
    }
  }

  private AccessToken token() throws RpcFailed {
    try {
      return tokens.token();
    } catch (TokenException noToken) {
      throw RpcFailed.noToken(noToken);
    }
  }

  /** The attempt bound, or what the call's timeout is if that is shorter. */
  private Duration boundBy(CallHeader header) {
    if (!header.hasTimeout()) {
      return bounds.attempt();
    }
    Duration timeout = Durations.ofProto(header.getTimeout());
    return timeout.compareTo(bounds.attempt()) < 0 ? timeout : bounds.attempt();
  }

  /**
   * {@code header} with its timeout cut to what is left of it after {@code spent}, or nothing once
   * none is left. The time is counted on the monotonic clock, so no step of the wall clock
   * lengthens it, and what is left is never above the timeout the caller gave.
   */
  private static Optional<CallHeader> withTimeLeft(CallHeader header, Duration spent) {
    if (!header.hasTimeout()) {
      return Optional.of(header);
    }
    Duration left = Durations.ofProto(header.getTimeout()).minus(spent);
    if (left.isZero() || left.isNegative()) {
      return Optional.empty();
    }
    return Optional.of(header.toBuilder().setTimeout(Durations.toProto(left)).build());
  }

  /** Whether the token of one submission was already renewed: a submission renews it once. */
  private static final class Renewal {
    private boolean renewed;

    /**
     * Whether a sending of the submission was answered UNAUTHENTICATED, which the node may have
     * read.
     */
    boolean answeredUnauthenticated() {
      return renewed;
    }

    boolean take() {
      if (renewed) {
        return false;
      }
      renewed = true;
      return true;
    }
  }

  /**
   * How one attempt at an rpc failed, with the status kept whole so that what it proves can be
   * read.
   */
  private static final class AttemptFailed extends Exception {
    private static final long serialVersionUID = 1L;

    private final transient RpcStatus status;
    private final transient RpcFailed noToken;
    private final boolean silent;

    private AttemptFailed(RpcStatus status, RpcFailed noToken, boolean silent) {
      super(null, null, false, false);
      this.status = status;
      this.noToken = noToken;
      this.silent = silent;
    }

    static AttemptFailed refused(RpcStatus status) {
      return new AttemptFailed(status, null, false);
    }

    static AttemptFailed silent() {
      return new AttemptFailed(null, null, true);
    }

    static AttemptFailed noToken(RpcFailed noToken) {
      return new AttemptFailed(null, noToken, false);
    }

    /** The failure of a request every sending of which was proved never written. */
    RpcFailed unwritten() {
      return RpcFailed.unwritten(status);
    }

    RpcFailed failed() {
      if (noToken != null) {
        return noToken;
      }
      return silent ? RpcFailed.noNodeAnswered() : RpcFailed.refused(status);
    }
  }
}
