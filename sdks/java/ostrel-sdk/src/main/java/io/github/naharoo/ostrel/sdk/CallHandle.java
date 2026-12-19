package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.function.Consumer;

/**
 * A call Ostrel accepted, which keeps running whether or not this handle is waited on.
 *
 * @param <Res> the response message of the op
 */
public final class CallHandle<Res extends MessageLite> {
  private final RunningCall running;
  private final Resolver<Res> resolver;
  private final Consumer<ProgressReport> observer;
  private Completion completion;

  /** Turns how the call ended into the response or the exception. */
  @FunctionalInterface
  interface Resolver<Res> {
    Res resolve(Completion completion, Optional<CallId> callId);
  }

  CallHandle(RunningCall running, Resolver<Res> resolver, Consumer<ProgressReport> observer) {
    this.running = running;
    this.resolver = resolver;
    this.observer = observer;
  }

  /**
   * The id of the call, which another process can attach to.
   *
   * @return the id
   */
  public CallId callId() {
    return running.call().callId();
  }

  /**
   * Waits for the call to end. The result is the same however often it is asked.
   *
   * @return the response
   * @throws CallException if the call ended without a response
   */
  public synchronized Res result() {
    if (completion == null) {
      completion = running.result(observer);
    }
    return resolver.resolve(completion, Optional.of(callId()));
  }

  /**
   * {@link #result()} as a future, awaited on a virtual thread.
   *
   * @return a future of the response, failed with the {@link CallException} the call ended with
   */
  public CompletableFuture<Res> resultAsync() {
    return Async.run("ostrel-result", this::result);
  }

  /**
   * Asks Ostrel to stop the call, for every party waiting on it.
   *
   * @param reason why, at most 256 characters
   * @return where the call stands afterwards
   * @throws IllegalArgumentException if the reason is longer than the gateway keeps
   * @throws CallException if the gateway could not be asked
   */
  public CallSnapshot cancel(String reason) {
    try {
      return running.cancel(reason);
    } catch (RpcFailed failed) {
      throw new CallException(Failure.interrupted(failed.beforeAccepted()), Optional.of(callId()));
    }
  }

  /** Stops waiting for the call without affecting it: it keeps running. */
  public void detach() {
    running.detach();
  }
}
