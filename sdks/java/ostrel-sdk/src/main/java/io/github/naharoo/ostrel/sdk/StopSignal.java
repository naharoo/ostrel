package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.Optional;
import java.util.concurrent.CancellationException;
import java.util.concurrent.locks.Condition;
import java.util.concurrent.locks.ReentrantLock;

/**
 * Why an attempt is being stopped, once it is: the first reason is the one the handler keeps. Read
 * by the handler's thread and set by the responder's.
 */
final class StopSignal {
  private final ReentrantLock lock = new ReentrantLock();
  private final Condition stopped = lock.newCondition();
  private final java.util.List<Runnable> listeners = new java.util.ArrayList<>();
  private Cancelled why;

  /** Runs {@code listener} when the attempt is stopped, at once if it was. */
  void whenStopped(Runnable listener) {
    lock.lock();
    try {
      if (why == null) {
        listeners.add(listener);
        return;
      }
    } finally {
      lock.unlock();
    }
    listener.run();
  }

  /**
   * Stops the attempt for a reason, unless it was stopped already.
   *
   * @return whether this reason is the one the handler keeps
   */
  boolean stopWith(Cancelled reason) {
    java.util.List<Runnable> toRun;
    lock.lock();
    try {
      if (why != null) {
        return false;
      }
      why = reason;
      stopped.signalAll();
      toRun = java.util.List.copyOf(listeners);
      listeners.clear();
    } finally {
      lock.unlock();
    }
    toRun.forEach(Runnable::run);
    return true;
  }

  Optional<Cancelled> why() {
    lock.lock();
    try {
      return Optional.ofNullable(why);
    } finally {
      lock.unlock();
    }
  }

  /**
   * Waits until the attempt is stopped.
   *
   * @throws CancellationException if the thread is interrupted, which keeps its interrupt
   */
  Cancelled await() {
    lock.lock();
    try {
      while (why == null) {
        stopped.await();
      }
      return why;
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw interruptedWhileWaiting();
    } finally {
      lock.unlock();
    }
  }

  /** Waits at most {@code bound} until the attempt is stopped. */
  Optional<Cancelled> await(Duration bound) {
    long remaining = bound.toNanos();
    lock.lock();
    try {
      while (why == null) {
        if (remaining <= 0) {
          return Optional.empty();
        }
        remaining = stopped.awaitNanos(remaining);
      }
      return Optional.of(why);
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw interruptedWhileWaiting();
    } finally {
      lock.unlock();
    }
  }

  private static CancellationException interruptedWhileWaiting() {
    return new CancellationException(
        "the thread of the handler was interrupted while it waited to be stopped");
  }
}
