package io.github.naharoo.ostrel.sdk;

import java.util.ArrayDeque;
import java.util.Deque;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.locks.Condition;
import java.util.concurrent.locks.ReentrantLock;

/**
 * The queue of events one actor takes from, in the order they were posted. Anything may post; the
 * actor alone takes.
 */
final class Mailbox {
  /** The thread that took was interrupted: the responder is being closed. */
  static final class Interrupted extends RuntimeException {
    private static final long serialVersionUID = 1L;

    Interrupted() {
      super(
          "the thread of the responder was interrupted while it waited for an event",
          null,
          false,
          false);
    }
  }

  private static final long IDLE_PATIENCE_SECONDS = 60;

  private final ReentrantLock lock = new ReentrantLock();
  private final Condition posted = lock.newCondition();
  private final Condition parked = lock.newCondition();
  private final Deque<Event> events = new ArrayDeque<>();
  private boolean waiting;
  private long postedTotal;
  private Thread taker;

  void post(Event event) {
    lock.lock();
    try {
      events.add(event);
      postedTotal++;
      posted.signal();
    } finally {
      lock.unlock();
    }
  }

  /** The next event, waiting for one if there is none. */
  Event take() {
    lock.lock();
    try {
      taker = Thread.currentThread();
      while (events.isEmpty()) {
        waiting = true;
        parked.signalAll();
        try {
          posted.await();
        } catch (InterruptedException interrupted) {
          waiting = false;
          Thread.currentThread().interrupt();
          throw new Interrupted();
        }
      }
      waiting = false;
      return events.poll();
    } finally {
      lock.unlock();
    }
  }

  /**
   * How many events were ever posted, which a test waits on for what a thread other than its own
   * posts.
   */
  long postedCount() {
    lock.lock();
    try {
      return postedTotal;
    } finally {
      lock.unlock();
    }
  }

  boolean hasEvents() {
    lock.lock();
    try {
      return !events.isEmpty();
    } finally {
      lock.unlock();
    }
  }

  /** Whether the taker is waiting and nothing is left for it to take. */
  boolean isIdle() {
    lock.lock();
    try {
      return waiting && events.isEmpty();
    } finally {
      lock.unlock();
    }
  }

  /** Waits until the taker has taken everything posted and waits for more. */
  void awaitIdle() {
    long remaining = TimeUnit.SECONDS.toNanos(IDLE_PATIENCE_SECONDS);
    lock.lock();
    try {
      while (!(waiting && events.isEmpty())) {
        if (remaining <= 0) {
          throw new AssertionError(
              "the taker did not go idle within " + IDLE_PATIENCE_SECONDS + "s");
        }
        try {
          remaining = parked.awaitNanos(remaining);
        } catch (InterruptedException interrupted) {
          Thread.currentThread().interrupt();
          throw new AssertionError(
              "interrupted while waiting for the taker to go idle", interrupted);
        }
      }
    } finally {
      lock.unlock();
    }
  }

  /**
   * Waits until the taker has taken everything posted and waits for more, or until {@code finished}
   * is done, which is when the taker returned and will never wait again.
   */
  @SuppressWarnings("FutureReturnValueIgnored")
  void awaitIdleOrFinished(java.util.concurrent.CompletableFuture<?> finished) {
    finished.whenComplete((done, failure) -> {
      lock.lock();
      try {
        parked.signalAll();
      } finally {
        lock.unlock();
      }
    });
    long remaining = TimeUnit.SECONDS.toNanos(IDLE_PATIENCE_SECONDS);
    lock.lock();
    try {
      while (!(waiting && events.isEmpty()) && !finished.isDone()) {
        if (remaining <= 0) {
          throw new AssertionError(
              "the taker neither went idle nor finished within " + IDLE_PATIENCE_SECONDS + "s");
        }
        try {
          remaining = parked.awaitNanos(remaining);
        } catch (InterruptedException interrupted) {
          Thread.currentThread().interrupt();
          throw new AssertionError("interrupted while waiting for the taker", interrupted);
        }
      }
    } finally {
      lock.unlock();
    }
  }

  /** Interrupts the thread that takes, so that a take that waits ends. */
  void interruptTaker() {
    lock.lock();
    try {
      if (taker != null) {
        taker.interrupt();
      }
    } finally {
      lock.unlock();
    }
  }
}
