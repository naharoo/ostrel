package io.github.naharoo.ostrel.sdk;

/** Attempts that run until the node says they are gone, for the tests that need one in flight. */
final class Seeding {
  private Seeding() {}

  /** Starts an attempt through the real entry, with a handler that waits to be stopped. */
  static void begin(Attempts attempts, AttemptKey key) {
    HandlerEntry waiting =
        HandlerEntry.rawUnary(
            "a.v1.S/M",
            (ctx, request) -> {
              ctx.awaitCancelled();
              throw ctx.cancelledError();
            });
    Served served =
        Invocations.read(
            Invoking.unary(key.callId(), key.attempt(), "wait").setRef(key.toWire()).build());
    boolean taken = attempts.start(((Served.Invocation) served).invoked(), waiting);
    if (!taken) {
      throw new AssertionError("the attempt " + key + " was running already");
    }
  }
}
