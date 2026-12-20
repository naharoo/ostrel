package io.github.naharoo.ostrel.sdk;

import java.util.concurrent.CompletableFuture;

/**
 * A responder that is running: it keeps a Session to the gateway, registers what its handlers
 * serve, and runs the handlers for the invocations the node sends.
 */
public final class Responder implements AutoCloseable {
  private final CompletableFuture<Void> ready;
  private final CompletableFuture<Void> ended;
  private final Shutdown shutdown;

  Responder(CompletableFuture<Void> ready, CompletableFuture<Void> ended, Shutdown shutdown) {
    this.ready = ready;
    this.ended = ended;
    this.shutdown = shutdown;
  }

  /**
   * Completes once the node holds every registration of the responder, and fails with the {@link
   * ServeException} the responder ended with when it ended first. It completes once: a Session that
   * is lost later does not undo it.
   *
   * @return the future
   */
  public CompletableFuture<Void> ready() {
    return ready.copy();
  }

  /**
   * Completes when the responder stopped, normally after a {@link #shutdown}, and fails with the
   * {@link ServeException} that ended it otherwise.
   *
   * @return the future
   */
  public CompletableFuture<Void> ended() {
    return ended.copy();
  }

  /**
   * Asks the responder to drain: it takes no more invocations, waits up to its drain timeout for
   * its handlers, gives up its registrations and closes the Session. Asking again changes nothing;
   * {@link #ended()} tells when it is done.
   */
  public void shutdown() {
    shutdown.request();
  }

  /** Drains the responder and waits for it to stop, whatever ended it. */
  @Override
  public void close() {
    shutdown.request();
    try {
      ended.join();
    } catch (java.util.concurrent.CompletionException ended) {
      // the failure that ended the responder is the one ended() reports; closing is not asking
    }
  }
}
