package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.Invocation;

/** Contexts of handlers, built from invocations as the runtime builds them. */
final class Ctxs {
  private Ctxs() {}

  static CallDetails details(Invocation.Builder invocation) {
    Served served = Invocations.read(invocation.build());
    return ((Served.Invocation) served).invoked().details();
  }

  static Ctx of(Invocation.Builder invocation, StopSignal stop, ProgressSlot progress) {
    return new Ctx(details(invocation), stop, progress);
  }

  static Ctx of(Invocation.Builder invocation) {
    return of(invocation, new StopSignal(), new ProgressSlot(() -> {}));
  }

  static Ctx unary() {
    return of(Invoking.unary(1, "x"));
  }
}
