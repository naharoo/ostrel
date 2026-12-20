package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.GetCallRequest;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import java.time.Duration;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Deque;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;

/** The rpcs of a gateway as a test scripts them: each asking is answered from a queue. */
final class ScriptedRpcs implements Rpcs {
  /** The statuses a connection can end an rpc with, by what they prove. */
  static final RpcStatus NEVER_WRITTEN =
      new RpcStatus(RpcCode.UNAVAILABLE, "connection refused", false, true);

  static final RpcStatus MAY_BE_WRITTEN =
      new RpcStatus(RpcCode.UNAVAILABLE, "connection reset", false, false);
  static final RpcStatus GATEWAY_UNAVAILABLE =
      new RpcStatus(RpcCode.UNAVAILABLE, "draining", true, false);
  static final RpcStatus UNAUTHENTICATED =
      new RpcStatus(RpcCode.UNAUTHENTICATED, "token expired", true, false);

  record Invoked(CallHeader header, AccessToken token, Following following, Link link) {}

  record Attached(AttachHeader header, AccessToken token, Following following) {}

  record Streamed(CallHeader header, AccessToken token) {}

  private final List<Invoked> invokes = new ArrayList<>();
  private final List<Attached> attaches = new ArrayList<>();
  private final List<Streamed> streamings = new ArrayList<>();

  record Sessioned(SessionClientFrame hello, AccessToken token) {}

  private final List<Sessioned> sessions = new ArrayList<>();
  private final Deque<Asking<? extends SessionLink>> sessionAnswers = new ArrayDeque<>();
  private final List<CancelRequest> cancels = new ArrayList<>();
  private final List<GetCallRequest> statusReads = new ArrayList<>();
  private final List<Optional<Generation>> abandoned = new ArrayList<>();
  private final Deque<Asking<Conversation>> invokeAnswers = new ArrayDeque<>();
  private final Deque<Asking<Conversation>> attachAnswers = new ArrayDeque<>();
  private final Deque<Asking<Conversation>> streamingAnswers = new ArrayDeque<>();
  private final Deque<Asking<CallStatus>> cancelAnswers = new ArrayDeque<>();
  private final Deque<Asking<CallStatus>> statusAnswers = new ArrayDeque<>();

  static <T> Asking<T> answered(T value, long generation) {
    return new Asking<>(
        CompletableFuture.completedFuture(value),
        CompletableFuture.completedFuture(null),
        new Generation(generation));
  }

  /** An rpc a connection ended before it carried anything, or after it carried the request. */
  static <T> Asking<T> failed(RpcStatus status, long generation) {
    CompletableFuture<T> answer = new CompletableFuture<>();
    answer.completeExceptionally(new RpcStatusException(status));
    CompletableFuture<Void> connected = new CompletableFuture<>();
    if (!status.provesNeverWritten()) {
      connected.complete(null);
    }
    return new Asking<>(answer, connected, new Generation(generation));
  }

  /** An rpc whose connection and answer the test completes by hand. */
  static <T> Asking<T> held(long generation) {
    return new Asking<>(
        new CompletableFuture<>(), new CompletableFuture<>(), new Generation(generation));
  }

  synchronized ScriptedRpcs willInvoke(Asking<Conversation> asking) {
    invokeAnswers.add(asking);
    return this;
  }

  synchronized ScriptedRpcs willInvokeStreaming(Asking<Conversation> asking) {
    streamingAnswers.add(asking);
    return this;
  }

  synchronized ScriptedRpcs willAttach(Asking<Conversation> asking) {
    attachAnswers.add(asking);
    return this;
  }

  synchronized ScriptedRpcs willSession(Asking<? extends SessionLink> asking) {
    sessionAnswers.add(asking);
    return this;
  }

  synchronized List<Sessioned> sessions() {
    return List.copyOf(sessions);
  }

  synchronized void awaitSessions(int count) {
    awaitSize(() -> sessions.size(), count, "sessions");
  }

  synchronized ScriptedRpcs willCancel(Asking<CallStatus> asking) {
    cancelAnswers.add(asking);
    return this;
  }

  synchronized ScriptedRpcs willReadStatus(Asking<CallStatus> asking) {
    statusAnswers.add(asking);
    return this;
  }

  synchronized List<Invoked> invokes() {
    return List.copyOf(invokes);
  }

  synchronized List<Streamed> streamings() {
    return List.copyOf(streamings);
  }

  synchronized List<Attached> attaches() {
    return List.copyOf(attaches);
  }

  synchronized List<CancelRequest> cancels() {
    return List.copyOf(cancels);
  }

  synchronized List<GetCallRequest> statusReads() {
    return List.copyOf(statusReads);
  }

  synchronized List<Optional<Generation>> abandoned() {
    return List.copyOf(abandoned);
  }

  /** Returns once {@code count} invokes were sent; fails after real time a test never reaches. */
  synchronized void awaitInvokes(int count) {
    awaitSize(() -> invokes.size(), count, "invokes");
  }

  synchronized void awaitStreamings(int count) {
    awaitSize(() -> streamings.size(), count, "streaming invokes");
  }

  synchronized void awaitAttaches(int count) {
    awaitSize(() -> attaches.size(), count, "attaches");
  }

  synchronized void awaitCancels(int count) {
    awaitSize(() -> cancels.size(), count, "cancels");
  }

  private void awaitSize(java.util.function.IntSupplier size, int count, String what) {
    long deadline =
        System.nanoTime() + Duration.ofSeconds(Background.FAILURE_BOUND_SECONDS).toNanos();
    while (size.getAsInt() < count) {
      long remaining = deadline - System.nanoTime();
      if (remaining <= 0) {
        throw new AssertionError("expected " + count + " " + what + ", saw " + size.getAsInt());
      }
      try {
        wait(remaining / 1_000_000, (int) (remaining % 1_000_000));
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new AssertionError("interrupted", interrupted);
      }
    }
  }

  private static <T> T next(Deque<T> answers, String what) {
    T next = answers.poll();
    if (next == null) {
      throw new AssertionError("an unexpected " + what + ": the test scripted no answer for it");
    }
    return next;
  }

  @Override
  public synchronized Asking<Conversation> invoke(
      CallHeader header, AccessToken token, Following following, Link link) {
    invokes.add(new Invoked(header, token, following, link));
    notifyAll();
    return next(invokeAnswers, "invoke");
  }

  @Override
  public synchronized Asking<Conversation> invokeStreaming(CallHeader header, AccessToken token) {
    streamings.add(new Streamed(header, token));
    notifyAll();
    return next(streamingAnswers, "streaming invoke");
  }

  @Override
  public synchronized Asking<Conversation> attach(
      AttachHeader header, AccessToken token, Following following) {
    attaches.add(new Attached(header, token, following));
    notifyAll();
    return next(attachAnswers, "attach");
  }

  @Override
  public synchronized Asking<? extends SessionLink> session(
      SessionClientFrame hello, AccessToken token) {
    sessions.add(new Sessioned(hello, token));
    notifyAll();
    return next(sessionAnswers, "session");
  }

  @Override
  public synchronized Asking<CallStatus> cancel(CancelRequest request, AccessToken token) {
    cancels.add(request);
    notifyAll();
    return next(cancelAnswers, "cancel");
  }

  @Override
  public synchronized Asking<CallStatus> callStatus(GetCallRequest request, AccessToken token) {
    statusReads.add(request);
    notifyAll();
    return next(statusAnswers, "status read");
  }

  @Override
  public synchronized void abandon(Optional<Generation> failed) {
    abandoned.add(failed);
  }
}
