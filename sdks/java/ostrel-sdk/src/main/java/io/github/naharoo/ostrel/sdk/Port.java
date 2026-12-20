package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Deque;
import java.util.List;
import java.util.Optional;
import java.util.OptionalLong;
import java.util.concurrent.CancellationException;
import java.util.concurrent.locks.Condition;
import java.util.concurrent.locks.ReentrantLock;

/**
 * The channels of a streaming attempt: the items the caller sent, waiting for the handler to read
 * them, and the items the handler sent, waiting for the responder to write them. The handler's
 * thread and the responder's share it; every change is made under one lock, and a waiting thread is
 * woken by any change or by the attempt being stopped.
 */
final class Port implements ItemSource, ItemSink {
  private static final System.Logger LOG = System.getLogger(Port.class.getName());

  private final StreamKind kind;
  private final StopSignal stop;
  private final Runnable wake;
  private final ReentrantLock lock = new ReentrantLock();
  private final Condition changed = lock.newCondition();
  private final StreamCredit credit;
  private final long maxItemBytes;
  private final long maxItems;
  private final Deque<Outbound.Item> outbox = new ArrayDeque<>();
  private final Deque<ByteString> incoming = new ArrayDeque<>();
  private long nextSeq = 1;
  private int pendingGrantItems;
  private long pendingGrantBytes;
  private long nextIn;
  private OptionalLong halfClosed = OptionalLong.empty();
  private IncomingException violation;
  private boolean finished;

  Port(StreamStart start, Optional<ByteString> firstItem, StopSignal stop, Runnable wake) {
    this.kind = start.kind();
    this.stop = stop;
    this.wake = wake;
    this.credit = StreamCredit.of(start.credits(), start.creditBytes());
    this.maxItemBytes = start.maxItemBytes();
    this.maxItems = start.maxItems();
    firstItem.ifPresent(incoming::add);
    this.nextIn = firstItem.isPresent() ? 2 : 1;
    stop.whenStopped(this::wakeWaiters);
  }

  private void wakeWaiters() {
    lock.lock();
    try {
      changed.signalAll();
    } finally {
      lock.unlock();
    }
  }

  /** An item the caller sent. */
  void item(long seq, ByteString payload) {
    if (!kind.hasUp()) {
      LOG.log(System.Logger.Level.DEBUG, "an item came for a call that has no channel up");
      return;
    }
    lock.lock();
    try {
      if (violation != null || finished) {
        return;
      }
      if (halfClosed.isPresent()) {
        violation = IncomingException.afterHalfClose();
      } else if (seq == nextIn) {
        incoming.add(payload);
        nextIn++;
      } else {
        violation = IncomingException.outOfOrder(nextIn, seq);
      }
      changed.signalAll();
    } finally {
      lock.unlock();
    }
  }

  /** What the caller added to the grant of the items the handler sends. */
  void credits(int items, long bytes) {
    if (!kind.hasDown()) {
      LOG.log(System.Logger.Level.DEBUG, "credits came for a call that has no channel down");
      return;
    }
    lock.lock();
    try {
      credit.add(items, bytes);
      changed.signalAll();
    } finally {
      lock.unlock();
    }
  }

  /** The caller sent nothing more: the marker is numbered one past its last item. */
  void halfClose(long seq) {
    if (!kind.hasUp()) {
      LOG.log(System.Logger.Level.DEBUG, "a half-close came for a call that has no channel up");
      return;
    }
    lock.lock();
    try {
      if (violation != null || finished) {
        return;
      }
      if (halfClosed.isPresent()) {
        if (halfClosed.getAsLong() != seq) {
          violation = IncomingException.afterHalfClose();
        }
      } else if (seq == nextIn) {
        halfClosed = OptionalLong.of(seq);
      } else {
        violation = IncomingException.outOfOrder(nextIn, seq);
      }
      changed.signalAll();
    } finally {
      lock.unlock();
    }
  }

  /**
   * At most {@code room} frames the handler owes the node: its items in the order it sent them,
   * then what it took of the caller's items, granted back as one frame.
   */
  List<Outbound> takeOutbound(int room) {
    lock.lock();
    try {
      List<Outbound> due = new ArrayList<>();
      while (due.size() < room && !outbox.isEmpty()) {
        due.add(outbox.poll());
      }
      if (due.size() < room && (pendingGrantItems != 0 || pendingGrantBytes != 0)) {
        due.add(new Outbound.Credits(pendingGrantItems, pendingGrantBytes));
        pendingGrantItems = 0;
        pendingGrantBytes = 0;
      }
      return due;
    } finally {
      lock.unlock();
    }
  }

  boolean hasOutbound() {
    lock.lock();
    try {
      return !outbox.isEmpty() || pendingGrantItems != 0 || pendingGrantBytes != 0;
    } finally {
      lock.unlock();
    }
  }

  @Override
  public void send(ByteString payload) {
    long length = payload.size();
    lock.lock();
    try {
      while (true) {
        Optional<Cancelled> why = stop.why();
        if (why.isPresent()) {
          throw SendException.stopped(why.get());
        }
        if (Long.compareUnsigned(length, maxItemBytes) > 0) {
          throw SendException.itemTooLarge(length, maxItemBytes);
        }
        if (maxItems != 0 && Long.compareUnsigned(nextSeq, maxItems) > 0) {
          throw SendException.tooManyItems(maxItems);
        }
        if (credit.tryTake(length)) {
          outbox.add(new Outbound.Item(nextSeq++, payload));
          break;
        }
        try {
          changed.await();
        } catch (InterruptedException interrupted) {
          Thread.currentThread().interrupt();
          throw SendException.interrupted(length);
        }
      }
    } finally {
      lock.unlock();
    }
    wake.run();
  }

  @Override
  public Optional<ByteString> next() {
    Optional<ByteString> read;
    lock.lock();
    try {
      read = take();
    } finally {
      lock.unlock();
    }
    if (read.isPresent()) {
      wake.run();
    }
    return read;
  }

  private Optional<ByteString> take() {
    while (true) {
      if (finished) {
        return Optional.empty();
      }
      Optional<Cancelled> why = stop.why();
      if (why.isPresent()) {
        finished = true;
        incoming.clear();
        throw IncomingException.stopped(why.get());
      }
      if (!incoming.isEmpty()) {
        ByteString item = incoming.poll();
        pendingGrantItems++;
        pendingGrantBytes += item.size();
        return Optional.of(item);
      }
      if (violation != null) {
        finished = true;
        IncomingException failed = violation;
        violation = null;
        throw failed;
      }
      if (halfClosed.isPresent()) {
        finished = true;
        return Optional.empty();
      }
      try {
        changed.await();
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new CancellationException(
            "the thread of the handler was interrupted while it waited for an item");
      }
    }
  }

  @Override
  public void close() {
    lock.lock();
    try {
      finished = true;
      incoming.clear();
      changed.signalAll();
    } finally {
      lock.unlock();
    }
  }
}
