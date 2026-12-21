package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.BaggageText.Member;
import io.github.naharoo.ostrel.sdk.HandlerTrace.Remote;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import io.opentelemetry.api.GlobalOpenTelemetry;
import io.opentelemetry.api.baggage.Baggage;
import io.opentelemetry.api.baggage.BaggageBuilder;
import io.opentelemetry.api.baggage.BaggageEntryMetadata;
import io.opentelemetry.api.trace.Span;
import io.opentelemetry.api.trace.SpanContext;
import io.opentelemetry.api.trace.SpanKind;
import io.opentelemetry.api.trace.StatusCode;
import io.opentelemetry.api.trace.TraceFlags;
import io.opentelemetry.api.trace.TraceState;
import io.opentelemetry.api.trace.TraceStateBuilder;
import io.opentelemetry.api.trace.Tracer;
import io.opentelemetry.context.Context;
import io.opentelemetry.context.ContextKey;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Supplier;

/**
 * The W3C trace context of a call, between the OpenTelemetry context of the application and the
 * wire. A caller injects the context it is in into the header of its call and runs the call under
 * an {@code ostrel.call} span; a responder runs its handler under an {@code ostrel.handle} span
 * that is a child of the span the invocation names. With no SDK registered the spans are no-ops:
 * the context the application already has is passed on as it is, and nothing is sent where it has
 * none.
 */
final class Propagation {
  private static final String TRACER = "ostrel-sdk";

  /** What a handler received, kept beside the context it was turned into. */
  private record Received(
      String baggageHeader,
      List<Member> members,
      String traceId,
      String tracestate,
      TraceState traceState) {}

  private static final ContextKey<Received> RECEIVED = ContextKey.named("ostrel.received");

  /** The {@code ostrel.call} span of a call, which ends when the call does. */
  static final class CallSpan {
    private static final CallSpan NONE = new CallSpan(Span.getInvalid(), Context.root());

    private final Span span;
    private final Context context;
    private final AtomicBoolean ended = new AtomicBoolean();

    private CallSpan(Span span, Context context) {
      this.span = span;
      this.context = context;
    }

    /** A span that records nothing and carries no trace, for a call that has none of its own. */
    static CallSpan none() {
      return NONE;
    }

    /** The context the call's header carries, or none where there is neither a span nor baggage. */
    Optional<TraceContext> trace() {
      return traceOf(context);
    }

    /**
     * Ends the span with how a start was answered: a call the node accepted is named and ends the
     * span, a call that ended before that ends it with that status.
     */
    void started(Started started) {
      switch (started) {
        case Started.Running running -> {
          accepted(running.running().call().callId());
          end();
        }
        case Started.Finished finished -> finish(finished.completion());
      }
    }

    /** Names the call the node accepted. */
    void accepted(CallId call) {
      span.setAttribute("ostrel.call_id", call.value());
    }

    /** Ends the span with how the call ended: an error status unless it was answered. */
    void finish(Completion completion) {
      if (ended.get()) {
        return;
      }
      switch (completion) {
        case Completion.Response response -> {}
        case Completion.Declared declared ->
            span.setStatus(StatusCode.ERROR, "the op answered with a declared error");
        case Completion.Failed failed ->
            span.setStatus(
                StatusCode.ERROR, "the call failed with " + failed.failure().code().name());
      }
      end();
    }

    /** Ends the span, once. */
    void end() {
      if (this != NONE && ended.compareAndSet(false, true)) {
        span.end();
      }
    }
  }

  private final Supplier<Tracer> tracer;

  Propagation(Supplier<Tracer> tracer) {
    this.tracer = tracer;
  }

  /** The propagation through the tracer the application registered, found at every use. */
  static Propagation global() {
    return new Propagation(() -> GlobalOpenTelemetry.getTracer(TRACER));
  }

  /** Starts the span of a call of {@code op} as a child of the current span. */
  CallSpan begin(String op) {
    Context parent = Context.current();
    Span span =
        tracer
            .get()
            .spanBuilder("ostrel.call " + op)
            .setParent(parent)
            .setSpanKind(SpanKind.CLIENT)
            .setAttribute("rpc.system", "ostrel")
            .setAttribute("ostrel.op", op)
            .startSpan();
    // A tracer with no provider behind it may hand back an invalid span: the ids of the current
    // context's span are what the header must carry then.
    return new CallSpan(span, span.getSpanContext().isValid() ? parent.with(span) : parent);
  }

  /** The current context as it is, for an attach, which starts no span. */
  Optional<TraceContext> current() {
    return traceOf(Context.current());
  }

  /**
   * The context a handler of {@code op}, serving {@code call}, runs in: a consumer span that is a
   * child of the span {@code trace} names, with the baggage {@code trace} carries.
   */
  Context handling(String op, String call, HandlerTrace trace) {
    Context parent = received(trace);
    Span span =
        tracer
            .get()
            .spanBuilder("ostrel.handle " + op)
            .setParent(parent)
            .setSpanKind(SpanKind.CONSUMER)
            .setAttribute("rpc.system", "ostrel")
            .setAttribute("ostrel.op", op)
            .setAttribute("ostrel.call_id", call)
            .startSpan();
    return span.getSpanContext().isValid() ? parent.with(span) : parent;
  }

  /**
   * The context of a caller that sent {@code trace}, with no span of its own: the remote span, the
   * baggage, and the text both came in, which a call made inside may forward as it is.
   */
  Context received(HandlerTrace trace) {
    Context context = Context.root();
    Optional<Remote> remote = trace.remote();
    TraceState view = TraceState.getDefault();
    if (remote.isPresent()) {
      view = viewOf(remote.get().tracestate());
      context =
          context.with(
              Span.wrap(
                  SpanContext.createFromRemoteParent(
                      remote.get().traceId(),
                      remote.get().spanId(),
                      TraceFlags.fromByte((byte) remote.get().flags()),
                      view)));
    }
    BaggageBuilder builder = Baggage.builder();
    for (Member member : trace.members()) {
      builder.put(member.key(), member.value(), BaggageEntryMetadata.create(member.properties()));
    }
    Baggage baggage = builder.build();
    context = baggage.storeInContext(context);
    return context.with(
        RECEIVED,
        new Received(
            trace.baggageHeader(),
            membersOf(baggage),
            remote.map(Remote::traceId).orElse(null),
            remote.map(Remote::tracestate).orElse(""),
            view));
  }

  /** What OpenTelemetry makes of a trace state, which a span of the same trace carries on. */
  private static TraceState viewOf(String header) {
    TraceStateBuilder builder = TraceState.builder();
    if (!header.isEmpty()) {
      for (String member : header.split(",", -1)) {
        int equals = member.indexOf('=');
        builder.put(member.substring(0, equals), member.substring(equals + 1));
      }
    }
    return builder.build();
  }

  private static Optional<TraceContext> traceOf(Context context) {
    SpanContext span = Span.fromContext(context).getSpanContext();
    String baggage = baggageOf(context);
    if (!span.isValid() && baggage.isEmpty()) {
      return Optional.empty();
    }
    return Optional.of(
        TraceContext.newBuilder()
            .setTraceparent(
                span.isValid()
                    ? "00-"
                        + span.getTraceId()
                        + "-"
                        + span.getSpanId()
                        + "-"
                        + span.getTraceFlags().asHex()
                    : "")
            .setTracestate(span.isValid() ? tracestateOf(span, context) : "")
            .setBaggage(baggage)
            .build());
  }

  /**
   * The trace state a span of the context sends. A span of the trace a handler received that still
   * carries the trace state the handler received sends the header that was read from the wire,
   * because OpenTelemetry's trace state has dropped what the Rust SDK keeps; any other span sends
   * its own.
   */
  private static String tracestateOf(SpanContext span, Context context) {
    Received received = context.get(RECEIVED);
    if (received != null
        && span.getTraceId().equals(received.traceId())
        && span.getTraceState().equals(received.traceState())) {
      return received.tracestate();
    }
    List<String> members = new ArrayList<>();
    span.getTraceState().forEach((key, value) -> members.add(key + "=" + value));
    return String.join(",", members);
  }

  /**
   * The baggage header of {@code context}: the text its handler received, if the baggage is as it
   * came, and else its members, keys as they are and values percent-encoded, each with its
   * properties.
   */
  private static String baggageOf(Context context) {
    List<Member> members = membersOf(Baggage.fromContext(context));
    Received received = context.get(RECEIVED);
    if (received != null && received.members().equals(members)) {
      return received.baggageHeader();
    }
    return BaggageText.encode(members);
  }

  private static List<Member> membersOf(Baggage baggage) {
    List<Member> members = new ArrayList<>();
    baggage.forEach((key, entry) ->
        members.add(new Member(key, entry.getValue(), entry.getMetadata().getValue())));
    members.sort(BaggageText.ORDER);
    return members;
  }
}
