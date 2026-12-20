package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.CancelCall;
import io.github.naharoo.ostrel.sdk.wire.Credits;
import io.github.naharoo.ostrel.sdk.wire.HalfClose;
import io.github.naharoo.ostrel.sdk.wire.InvokeClientFrame;
import io.github.naharoo.ostrel.sdk.wire.Item;
import java.util.OptionalLong;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.locks.Condition;
import java.util.concurrent.locks.ReentrantLock;

/**
 * A streaming call Ostrel accepted. A thread of its own reads the stream whether or not anyone
 * waits on it, so the credit that arrives is counted while a caller waits for something else. The
 * stream is never opened again, never attached to, and no item is ever written twice: an item is
 * the bytes it was given, written once.
 *
 * <p>The three patterns use different halves: a request-stream is read with {@link #next}, a
 * stream-request is written and answered with {@link #response}, a channel is written and read.
 */
final class StreamingCall {
  /** The wait of a reader for the next item. */
  static final Wait ITEM_WAIT = Wait.named("sdk-stream-item");

  /** The wait of a caller for the response of a stream-request. */
  static final Wait RESPONSE_WAIT = Wait.named("sdk-stream-response");

  /** Why the sender of a streaming call was abandoned before it was closed, as the cancel says. */
  static final String DROPPED_SENDER = "the sender was dropped before it was closed";

  /** The exchange pattern of a streaming call, which says what its stream may carry. */
  enum Pattern {
    REQUEST_STREAM,
    STREAM_REQUEST,
    CHANNEL;

    /** Whether the responder sends items. */
    boolean receivesItems() {
      return this != STREAM_REQUEST;
    }

    /** Whether the caller sends items, and the node tells it what it may send. */
    boolean sendsItems() {
      return this != REQUEST_STREAM;
    }
  }

  /**
   * A streaming call Ostrel accepted, with the stream it is read on.
   *
   * @param calls the calls of the client, which the call is cancelled through
   * @param stream the stream the call was accepted on
   * @param call the accepted call
   * @param firstItemLength the length of the first item the header carried, if it carried one
   * @param span the span of the call, which ends when the call does
   */
  record Opened(
      Calls calls,
      CallStream stream,
      AcceptedCall call,
      OptionalLong firstItemLength,
      Propagation.CallSpan span) {
    Opened(Calls calls, CallStream stream, AcceptedCall call, OptionalLong firstItemLength) {
      this(calls, stream, call, firstItemLength, Propagation.CallSpan.none());
    }
  }

  /**
   * What the node granted the caller to send, items and bytes, since the call was accepted, used or
   * not.
   *
   * @param items the items, an unsigned 32-bit number
   * @param bytes the bytes, an unsigned 64-bit number
   */
  record Granted(long items, long bytes) {}

  /** What the consumer of the items of a call takes next. */
  sealed interface Taken {
    /** One item the responder sent. */
    record Item(ByteString payload) implements Taken {}

    /** The call ended with no more to say: ok, and no payload. */
    record End() implements Taken {}

    /** The call ended in an error the op declares, or any other outcome. */
    record Failed(Completion completion) implements Taken {}
  }

  /** What the thread that reads the stream hands to the consumer of the items. */
  private sealed interface Delivered {
    record Item(ByteString payload) implements Delivered {}

    record Last(Taken ending) implements Delivered {}
  }

  private final Calls calls;
  private final Conversation conversation;
  private final AcceptedCall call;
  private final Propagation.CallSpan span;
  private final Pattern pattern;
  private final long windowBytes;
  private final ReentrantLock lock = new ReentrantLock();
  private final Condition changed = lock.newCondition();
  private final StreamCredit credit;
  private boolean ended;
  private final ReentrantLock sending = new ReentrantLock();
  private long nextSeq;
  private final AtomicBoolean senderClosed = new AtomicBoolean();
  private final LinkedBlockingQueue<Delivered> delivered = new LinkedBlockingQueue<>();
  private final CompletableFuture<Completion> response = new CompletableFuture<>();
  private boolean finishedReading;

  private StreamingCall(Opened opened, Pattern pattern) {
    this.calls = opened.calls();
    this.conversation = opened.stream().conversation();
    this.call = opened.call();
    this.span = opened.span();
    this.pattern = pattern;
    this.windowBytes = call.upCreditBytes();
    this.credit = StreamCredit.of(call.upCredits(), call.upCreditBytes());
    opened.firstItemLength().ifPresent(credit::tryTake);
    this.nextSeq = opened.firstItemLength().isPresent() ? 2 : 1;
  }

  /** Starts reading the stream of an accepted call. */
  static StreamingCall start(Opened opened, Pattern pattern) {
    StreamingCall started = new StreamingCall(opened, pattern);
    Thread.ofVirtual().name("ostrel-stream-pump").start(() -> started.pump(opened.stream()));
    return started;
  }

  AcceptedCall call() {
    return call;
  }

  /** Everything the node granted so far, which shows that a grant it sent was counted. */
  Granted granted() {
    lock.lock();
    try {
      return new Granted(credit.grantedItems(), credit.grantedBytes());
    } finally {
      lock.unlock();
    }
  }

  CallId callId() {
    return call.callId();
  }

  // ------------------------------------------------------------------ reading

  /**
   * The next item, or how the call ended, once; the end again after that. Taking an item grants the
   * responder credit for one item and its bytes, and no sooner.
   */
  synchronized Taken next() {
    if (finishedReading) {
      return new Taken.End();
    }
    Delivered next;
    try {
      next = delivered.take();
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw new Time.Interrupted(ITEM_WAIT);
    }
    return switch (next) {
      case Delivered.Item item -> {
        write(
            InvokeClientFrame.newBuilder()
                .setCredits(Credits.newBuilder().setItems(1).setBytes(item.payload().size()))
                .build());
        yield new Taken.Item(item.payload());
      }
      case Delivered.Last last -> {
        finishedReading = true;
        yield last.ending();
      }
    };
  }

  /** How the call ended, once it did: the response of a stream-request. */
  Completion response() {
    try {
      return response.get();
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw new Time.Interrupted(RESPONSE_WAIT);
    } catch (ExecutionException neverFails) {
      throw new IllegalStateException(neverFails.getCause());
    }
  }

  /** Stops reading: the stream is closed, which a node reads as the caller leaving. */
  void close() {
    conversation.close();
  }

  /** Asks Ostrel to stop the call, for every party waiting on it. */
  CallSnapshot cancel(String reason) throws RpcFailed {
    return calls.cancel(call.callId(), reason);
  }

  // ------------------------------------------------------------------ writing

  /**
   * Writes one item once the grant covers it, waiting for credit while it does not. The item is
   * written as the bytes it is, which is what the node deduplicates on.
   */
  void send(ByteString item) {
    sending.lock();
    try {
      if (senderClosed.get()) {
        throw SendException.senderClosed();
      }
      long length = item.size();
      if (windowBytes != 0 && Long.compareUnsigned(length, windowBytes) > 0) {
        throw SendException.largerThanTheWindow(length, windowBytes);
      }
      takeCredit(length);
      write(
          InvokeClientFrame.newBuilder()
              .setItem(Item.newBuilder().setSeq(nextSeq).setPayload(item))
              .build());
      nextSeq++;
    } finally {
      sending.unlock();
    }
  }

  /** Half-closes the call: the caller sends nothing more. It needs no credit. */
  void halfClose() {
    sending.lock();
    try {
      if (senderClosed.get()) {
        throw SendException.senderClosed();
      }
      if (hasEnded()) {
        throw SendException.callEndedBeforeClose();
      }
      senderClosed.set(true);
      write(
          InvokeClientFrame.newBuilder()
              .setHalfClose(HalfClose.newBuilder().setSeq(nextSeq))
              .build());
    } finally {
      sending.unlock();
    }
  }

  /**
   * Gives the sender up. A sender abandoned before it was closed cancels the call, because the node
   * would wait for items that will never come; one that was closed, or whose call ended, leaves the
   * call as it is.
   */
  void abandon() {
    if (senderClosed.compareAndSet(false, true) && !hasEnded()) {
      write(
          InvokeClientFrame.newBuilder()
              .setCancel(CancelCall.newBuilder().setReason(DROPPED_SENDER))
              .build());
    }
  }

  private void takeCredit(long length) {
    lock.lock();
    try {
      while (true) {
        if (ended) {
          throw SendException.callEnded(length);
        }
        if (credit.tryTake(length)) {
          return;
        }
        changed.await();
      }
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw SendException.interrupted(length);
    } finally {
      lock.unlock();
    }
  }

  private boolean hasEnded() {
    lock.lock();
    try {
      return ended;
    } finally {
      lock.unlock();
    }
  }

  private void write(InvokeClientFrame frame) {
    conversation.write(frame);
  }

  // ------------------------------------------------------------------ the thread that reads

  private void pump(CallStream stream) {
    Completion ending = null;
    try {
      while (ending == null) {
        ending = act(stream.readStreaming());
      }
    } finally {
      finish(
          ending == null ? failed(new Interruption.StreamLost(new StreamBroken.Closed())) : ending);
      conversation.close();
    }
  }

  /** What one read of the stream says: nothing yet, or how the call ended. */
  private Completion act(StreamRead read) {
    if (read instanceof StreamRead.Item item) {
      if (!pattern.receivesItems()) {
        return unexpected(ProtocolViolation.FrameKind.ITEM);
      }
      delivered.add(new Delivered.Item(item.item().getPayload()));
      return null;
    }
    if (read instanceof StreamRead.Credits grant) {
      if (!pattern.sendsItems()) {
        return unexpected(ProtocolViolation.FrameKind.CREDITS);
      }
      lock.lock();
      try {
        credit.add(grant.credits().getItems(), grant.credits().getBytes());
        changed.signalAll();
      } finally {
        lock.unlock();
      }
      return null;
    }
    return switch (read) {
      case StreamRead.Final last -> last.completion();
      case StreamRead.Accepted again ->
          failed(new Interruption.Protocol(ProtocolViolation.acceptedTwice()));
      case StreamRead.Broken broken -> failed(new Interruption.StreamLost(broken.broken()));
      case StreamRead.Violated violated -> failed(new Interruption.Protocol(violated.violation()));
      case StreamRead.Item item -> throw new AssertionError("handled above");
      case StreamRead.Credits credits -> throw new AssertionError("handled above");
    };
  }

  private static Completion unexpected(ProtocolViolation.FrameKind frame) {
    return failed(new Interruption.Protocol(ProtocolViolation.unexpectedFrame(frame)));
  }

  private static Completion failed(Interruption interruption) {
    return Completion.failed(interruption);
  }

  /** Records that the call ended, wakes what waits on it, and hands the end to its reader. */
  private void finish(Completion ending) {
    span.finish(ending);
    lock.lock();
    try {
      ended = true;
      changed.signalAll();
    } finally {
      lock.unlock();
    }
    if (pattern.receivesItems()) {
      delivered.add(new Delivered.Last(endOfItems(ending)));
    } else {
      response.complete(ending);
    }
  }

  /**
   * How the items of a call end: a call that answers in items ends ok with no payload, and any
   * payload on that end, or any other outcome, is the end as an error.
   */
  private static Taken endOfItems(Completion ending) {
    return switch (ending) {
      case Completion.Response response ->
          response.payload().length == 0
              ? new Taken.End()
              : new Taken.Failed(
                  failed(new Interruption.Protocol(ProtocolViolation.payloadOnAStreamEnd())));
      case Completion.Declared declared -> new Taken.Failed(declared);
      case Completion.Failed failure -> new Taken.Failed(failure);
    };
  }
}
