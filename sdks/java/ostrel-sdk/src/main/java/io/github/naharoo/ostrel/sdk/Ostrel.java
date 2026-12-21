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
   * A responder of {@code handlers}, to be narrowed with the settings of {@link Serve} and started.
   *
   * @param handlers what the responder serves
   * @return the builder of the responder
   */
  public Serve serve(Handlers handlers) {
    return new Serve(calls.gateway(), handlers);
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
    op.requirePattern("call", Op.Pattern.UNARY, Op.Pattern.BROADCAST);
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
    op.requirePattern("start", Op.Pattern.UNARY, Op.Pattern.BROADCAST);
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
    op.requirePattern("attach", Op.Pattern.UNARY, Op.Pattern.BROADCAST);
    Started started =
        calls.attach(callId, Optional.of(op.id()), Optional.empty(), Following.RESULT);
    return new Attachment<>(started, op::resolve, Ostrel::ignored);
  }

  /**
   * Opens a request-stream call and answers once Ostrel accepted it. A streaming call is sent once
   * and never submitted again.
   *
   * @param op the op
   * @param request the request
   * @param options what the caller tightens
   * @param <Req> the request message
   * @param <Res> the message of an item of the response
   * @param <E> the errors the op declares
   * @return the items of the response
   * @throws CallException if the call ended before it was accepted, or an option is refused
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      ServerStream<Res> requestStream(Op<Req, Res, E> op, Req request, CallOptions options) {
    op.requirePattern("requestStream", Op.Pattern.REQUEST_STREAM);
    return new ServerStream<>(
        open(op.prepare(request, options), StreamingCall.Pattern.REQUEST_STREAM), op);
  }

  /**
   * Opens a stream-request call, whose items are sent with the stream returned.
   *
   * @param op the op
   * @param options what the caller tightens
   * @param <Req> the message of an item of the request
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the stream to send the items to
   * @throws CallException if the call ended before it was accepted, or an option is refused
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      ClientStream<Req, Res> streamRequest(Op<Req, Res, E> op, CallOptions options) {
    op.requirePattern("streamRequest", Op.Pattern.STREAM_REQUEST);
    return new ClientStream<>(
        open(op.prepareOpening(options), StreamingCall.Pattern.STREAM_REQUEST), op);
  }

  /**
   * Opens a stream-request call whose header carries {@code first} as its first item.
   *
   * @param op the op
   * @param options what the caller tightens
   * @param first the first item
   * @param <Req> the message of an item of the request
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the stream to send the other items to
   * @throws CallException if the call ended before it was accepted, or an option is refused
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      ClientStream<Req, Res> streamRequest(Op<Req, Res, E> op, CallOptions options, Req first) {
    op.requirePattern("streamRequest", Op.Pattern.STREAM_REQUEST);
    return new ClientStream<>(
        open(op.prepareFirst(first, options), StreamingCall.Pattern.STREAM_REQUEST), op);
  }

  /**
   * Opens a channel call, whose items both parties send with the stream returned.
   *
   * @param op the op
   * @param options what the caller tightens
   * @param <Req> the message of an item the caller sends
   * @param <Res> the message of an item the responder sends
   * @param <E> the errors the op declares
   * @return the stream
   * @throws CallException if the call ended before it was accepted, or an option is refused
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      BidiStream<Req, Res> channel(Op<Req, Res, E> op, CallOptions options) {
    op.requirePattern("channel", Op.Pattern.CHANNEL);
    return new BidiStream<>(open(op.prepareOpening(options), StreamingCall.Pattern.CHANNEL), op);
  }

  /**
   * Opens a channel call whose header carries {@code first} as its first item.
   *
   * @param op the op
   * @param options what the caller tightens
   * @param first the first item
   * @param <Req> the message of an item the caller sends
   * @param <Res> the message of an item the responder sends
   * @param <E> the errors the op declares
   * @return the stream
   * @throws CallException if the call ended before it was accepted, or an option is refused
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      BidiStream<Req, Res> channel(Op<Req, Res, E> op, CallOptions options, Req first) {
    op.requirePattern("channel", Op.Pattern.CHANNEL);
    return new BidiStream<>(
        open(op.prepareFirst(first, options), StreamingCall.Pattern.CHANNEL), op);
  }

  private StreamingCall open(CallRequest request, StreamingCall.Pattern pattern) {
    return switch (calls.openStreaming(request)) {
      case Either.Left<StreamingCall.Opened, Failure> opened ->
          StreamingCall.start(opened.value(), pattern);
      case Either.Right<StreamingCall.Opened, Failure> failed ->
          throw new CallException(failed.value(), failed.value().callId());
    };
  }

  /**
   * Starts a Broadcast and returns once Ostrel accepted it, to read its branches as each ends.
   *
   * @param op the op
   * @param request the request
   * @param options what the caller tightens
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the branches
   * @throws CallException if the call ended before it was accepted, or an option is refused
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Branches<Res> branches(Op<Req, Res, E> op, Req request, CallOptions options) {
    op.requirePattern("branches", Op.Pattern.BROADCAST);
    Consumer<ProgressReport> observer = options.onProgress().orElse(Ostrel::ignored);
    Started started = calls.start(op.prepare(request, options), Following.BRANCHES);
    if (started instanceof Started.Finished finished) {
      op.resolve(finished.completion(), Optional.empty());
      throw new IllegalStateException("a call that ended before it was accepted has a response");
    }
    BroadcastCall call = BroadcastCall.of(started);
    return new Branches<>(call, op, calls, call.callId().orElseThrow(), observer);
  }

  /**
   * Starts a Broadcast and waits for it to be decided.
   *
   * @param op the op
   * @param request the request
   * @param options what the caller tightens
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return how the call ended, with every branch of it; a call that ended before it was accepted
   *     has no branch and fails from {@link Collected#response}
   * @throws CallException if an option is refused
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Collected<Res> collect(Op<Req, Res, E> op, Req request, CallOptions options) {
    op.requirePattern("collect", Op.Pattern.BROADCAST);
    Consumer<ProgressReport> observer = options.onProgress().orElse(Ostrel::ignored);
    BroadcastCall call =
        BroadcastCall.of(calls.start(op.prepare(request, options), Following.BRANCHES));
    BroadcastEnd end = call.collect(observer);
    call.close();
    return new Collected<>(end, op, call.callId());
  }

  /**
   * Joins a Broadcast another stream or another process started: its branches as they end, with
   * those that ended already.
   *
   * @param op the op the call is of, which the gateway checks
   * @param callId the call
   * @param <Req> the request message
   * @param <Res> the response message
   * @param <E> the errors the op declares
   * @return the branches; a call that cannot be joined has none and fails from {@link
   *     Branches#collect}
   */
  public <Req extends MessageLite, Res extends MessageLite, E extends DeclaredReply>
      Branches<Res> attachBroadcast(Op<Req, Res, E> op, CallId callId) {
    op.requirePattern("attachBroadcast", Op.Pattern.BROADCAST);
    BroadcastCall call =
        BroadcastCall.of(
            calls.attach(callId, Optional.of(op.id()), Optional.empty(), Following.BRANCHES));
    return new Branches<>(call, op, calls, callId, Ostrel::ignored);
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
