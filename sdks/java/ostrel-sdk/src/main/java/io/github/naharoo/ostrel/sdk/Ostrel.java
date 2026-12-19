package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;

/**
 * The client of an Ostrel gateway: what a generated stub calls. A call blocks the thread that makes
 * it, which is cheap on a virtual thread, and one client serves every thread.
 */
public final class Ostrel implements AutoCloseable {
  private static void ignored(ProgressReport report) {}

  private final Calls calls;
  private final Runnable closer;
  private final AtomicBoolean closed = new AtomicBoolean();

  Ostrel(Calls calls, Runnable closer) {
    this.calls = calls;
    this.closer = closer;
  }

  /**
   * A client of the gateway the configuration names. Nothing connects until the first call.
   *
   * @param config where the gateway is and what the client authenticates with
   * @return the client
   */
  public static Ostrel connect(Config config) {
    return connect(config, Time.runtime(), Backoff.uniform());
  }

  /** A client reading the time from {@code time}, which a conformance driver moves by hand. */
  static Ostrel connect(Config config, Time time, Backoff backoff) {
    GrpcRpcs rpcs =
        GrpcRpcs.over(
            new ConnectionPool(() ->
                GrpcRpcs.dial(config.endpoint(), config.certificateAuthority(), config.bounds())));
    ClientTokens tokens =
        new ClientTokens(
                config.credentials(),
                TokenSource.over(config.tokenEndpoint(), config.certificateAuthority(), time),
                time)
            .withTokenEndpoint(config.tokenEndpoint());
    Gateway gateway = new Gateway(rpcs, tokens, backoff, time, config.bounds());
    return new Ostrel(new Calls(gateway), rpcs::close);
  }

  /**
   * Fetches the first token now, so that a client whose credentials are refused is known before the
   * first call.
   */
  void holdToken() throws RpcFailed {
    calls.gateway().holdToken();
  }

  /** The calls of this client, which a conformance driver follows by hand. */
  Calls calls() {
    return calls;
  }

  /**
   * A client configured from the environment of this process.
   *
   * @return the client
   */
  public static Ostrel fromEnvironment() {
    return connect(Config.fromEnvironment());
  }

  /**
   * Makes a call and waits for its response.
   *
   * @param op the op
   * @param request the request
   * @param options what the caller tightens
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the response
   * @throws CallException if the call ended without a response, or an option is refused
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply> Res call(
      Op<Req, Res, E> op, Req request, CallOptions options) {
    Consumer<ProgressReport> observer = options.onProgress().orElse(Ostrel::ignored);
    return switch (calls.start(op.prepare(request, options), Following.RESULT)) {
      case Started.Running running ->
          op.resolve(
              running.running().result(observer), Optional.of(running.running().call().callId()));
      case Started.Finished finished -> op.resolve(finished.completion(), Optional.empty());
    };
  }

  /**
   * {@link #call} as a future, awaited on a virtual thread.
   *
   * @param op the op
   * @param request the request
   * @param options what the caller tightens
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return a future of the response, failed with the {@link CallException} the call ended with
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      CompletableFuture<Res> callAsync(Op<Req, Res, E> op, Req request, CallOptions options) {
    return Async.run("ostrel-call", () -> call(op, request, options));
  }

  /**
   * Submits a call and returns once Ostrel accepted it, so that it can be awaited, attached to from
   * elsewhere or cancelled.
   *
   * @param op the op
   * @param request the request
   * @param options what the caller tightens
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the accepted call
   * @throws CallException if the call ended before it was accepted
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      CallHandle<Res> start(Op<Req, Res, E> op, Req request, CallOptions options) {
    Consumer<ProgressReport> observer = options.onProgress().orElse(Ostrel::ignored);
    return switch (calls.start(op.prepare(request, options), Following.RESULT)) {
      case Started.Running running -> new CallHandle<>(running.running(), op::resolve, observer);
      case Started.Finished finished -> {
        op.resolve(finished.completion(), Optional.empty());
        throw new IllegalStateException("a call that ended before it was accepted has a response");
      }
    };
  }

  /**
   * Waits on a call that was started elsewhere, by its id.
   *
   * @param op the op the call is of, which the gateway checks
   * @param callId the call
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the attachment
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Attachment<Res> attach(Op<Req, Res, E> op, CallId callId) {
    Started started =
        calls.attach(callId, Optional.of(op.id()), Optional.empty(), Following.RESULT);
    return new Attachment<>(started, op::resolve, Ostrel::ignored);
  }

  /**
   * Asks Ostrel to stop a call, for every party waiting on it.
   *
   * @param callId the call
   * @param reason why, at most 256 characters
   * @return where the call stands afterwards
   * @throws IllegalArgumentException if the reason is longer than the gateway keeps
   * @throws CallException if the gateway could not be asked
   */
  public CallSnapshot cancel(CallId callId, String reason) {
    try {
      return calls.cancel(callId, reason);
    } catch (RpcFailed failed) {
      throw new CallException(Failure.interrupted(failed.onAttach()), Optional.of(callId));
    }
  }

  /**
   * Asks Ostrel to stop the call a key names for an op.
   *
   * @param op the op
   * @param key the call's idempotency key
   * @param reason why, at most 256 characters
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return where the call stands afterwards
   * @throws IllegalArgumentException if the reason is longer than the gateway keeps
   * @throws CallException if the gateway could not be asked
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      CallSnapshot cancelByKey(Op<Req, Res, E> op, String key, String reason) {
    try {
      return calls.cancelByKey(op.id(), key, reason);
    } catch (RpcFailed failed) {
      throw new CallException(Failure.interrupted(failed.onAttach()), Optional.empty());
    }
  }

  /**
   * Where a call stands, without waiting on it.
   *
   * @param callId the call
   * @return the snapshot
   * @throws CallException if the gateway could not be asked
   */
  public CallSnapshot status(CallId callId) {
    try {
      return calls.status(callId, false);
    } catch (RpcFailed failed) {
      throw new CallException(Failure.interrupted(failed.onAttach()), Optional.of(callId));
    }
  }

  /** Closes the connections of this client. Closing it again does nothing. */
  @Override
  public void close() {
    if (closed.compareAndSet(false, true)) {
      closer.run();
    }
  }
}
