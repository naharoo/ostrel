package io.github.naharoo.ostrel.sdk;

import io.grpc.ManagedChannel;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.function.Supplier;

/**
 * The connections of one client, which it owns so that it can tell a request that never left it:
 * one shared by the rpcs that start on it, remade when it fails, and one made for a single request
 * so that a request is not sent on the connection that refused an earlier one.
 *
 * <p>An rpc goes over one HTTP/2 connection and a call has one {@code Invoke} stream, so a
 * connection of its own is a channel of its own: a channel is one connection to the one address.
 */
final class ConnectionPool implements AutoCloseable {
  /** A connection lent to one rpc. */
  final class Lease {
    private final Generation generation;
    private final ManagedChannel channel;
    private final boolean shared;

    private Lease(Generation generation, ManagedChannel channel, boolean shared) {
      this.generation = generation;
      this.channel = channel;
      this.shared = shared;
    }

    Generation generation() {
      return generation;
    }

    ManagedChannel channel() {
      return channel;
    }

    /** Gives the connection back: a fresh one is closed, the shared one stays for the next rpc. */
    void release() {
      if (!shared) {
        synchronized (ConnectionPool.this) {
          fresh.remove(this);
        }
        channel.shutdown();
      }
    }
  }

  private final Supplier<ManagedChannel> dial;
  private final List<Lease> fresh = new ArrayList<>();
  private Lease shared;
  private long generations;
  private boolean closed;

  /**
   * A pool whose connections are the channels {@code dial} makes, each to the same node address.
   */
  ConnectionPool(Supplier<ManagedChannel> dial) {
    this.dial = dial;
  }

  /** The connection every rpc shares, made when it is first asked for. */
  synchronized Lease shared() {
    refuseWhenClosed();
    if (shared == null) {
      shared = lease(true);
    }
    return shared;
  }

  /** A connection of its own, never the shared one. */
  synchronized Lease fresh() {
    refuseWhenClosed();
    Lease lease = lease(false);
    fresh.add(lease);
    return lease;
  }

  /**
   * Gives up the shared connection if {@code failed} is it, or says nothing of which one failed:
   * the rpcs that start after it make a new one, and those open on the old one go on over it. A
   * connection made since {@code failed} was sent on is not the one that failed and is kept.
   */
  synchronized void abandon(Optional<Generation> failed) {
    if (shared != null
        && failed.map(generation -> generation.equals(shared.generation)).orElse(true)) {
      shared.channel.shutdown();
      shared = null;
    }
  }

  @Override
  public synchronized void close() {
    closed = true;
    if (shared != null) {
      shared.channel.shutdown();
    }
    fresh.forEach(lease -> lease.channel.shutdown());
  }

  private Lease lease(boolean shared) {
    generations++;
    return new Lease(new Generation(generations), dial.get(), shared);
  }

  private void refuseWhenClosed() {
    if (closed) {
      throw new IllegalStateException("the client is closed");
    }
  }
}
