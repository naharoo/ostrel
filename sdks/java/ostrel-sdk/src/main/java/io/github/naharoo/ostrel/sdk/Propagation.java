package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import io.opentelemetry.api.trace.Tracer;
import io.opentelemetry.context.Context;
import java.util.Optional;
import java.util.function.Supplier;

/**
 * The W3C trace context of a call, between the OpenTelemetry context of the application and the
 * wire.
 */
@SuppressWarnings("DoNotCallSuggester")
final class Propagation {
  /** The {@code ostrel.call} span of a call, which ends when the call does. */
  static final class CallSpan {
    Optional<TraceContext> trace() {
      throw new UnsupportedOperationException("not built yet");
    }

    void accepted(CallId call) {
      throw new UnsupportedOperationException("not built yet");
    }

    void finish(Completion completion) {
      throw new UnsupportedOperationException("not built yet");
    }

    void end() {
      throw new UnsupportedOperationException("not built yet");
    }
  }

  Propagation(Supplier<Tracer> tracer) {
    throw new UnsupportedOperationException("not built yet");
  }

  static Propagation global() {
    throw new UnsupportedOperationException("not built yet");
  }

  CallSpan begin(String op) {
    throw new UnsupportedOperationException("not built yet");
  }

  Optional<TraceContext> current() {
    throw new UnsupportedOperationException("not built yet");
  }

  Context handling(String op, CallId call, HandlerTrace trace) {
    throw new UnsupportedOperationException("not built yet");
  }
}
