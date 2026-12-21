package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;

import com.google.protobuf.ByteString;
import com.google.protobuf.StringValue;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import io.opentelemetry.api.OpenTelemetry;
import io.opentelemetry.api.baggage.Baggage;
import io.opentelemetry.api.trace.Span;
import io.opentelemetry.api.trace.SpanKind;
import io.opentelemetry.api.trace.StatusCode;
import io.opentelemetry.api.trace.Tracer;
import io.opentelemetry.sdk.testing.exporter.InMemorySpanExporter;
import io.opentelemetry.sdk.trace.SdkTracerProvider;
import io.opentelemetry.sdk.trace.data.SpanData;
import io.opentelemetry.sdk.trace.export.SimpleSpanProcessor;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

/**
 * The context a handler runs in and the span it runs under, as the trace of its invocation says.
 */
class HandlerTracingTest {
  private static final String TRACE = "0af7651916cd43dd8448eb211c80319c";
  private static final String PARENT = "b7ad6b7169203331";

  private static final Ctx CTX =
      Ctxs.of(
          Invoking.unary(1, "x")
              .setTrace(
                  TraceContext.newBuilder()
                      .setTraceparent("00-" + TRACE + "-" + PARENT + "-01")
                      .setBaggage("user=ada")));

  private static final class Recorded {
    final InMemorySpanExporter exporter = InMemorySpanExporter.create();
    final Propagation propagation;

    Recorded() {
      Tracer tracer =
          SdkTracerProvider.builder()
              .addSpanProcessor(SimpleSpanProcessor.create(exporter))
              .build()
              .get("ostrel-sdk");
      propagation = new Propagation(() -> tracer);
    }

    SpanData only() {
      List<SpanData> finished = exporter.getFinishedSpanItems();
      assertEquals(1, finished.size());
      return finished.get(0);
    }
  }

  private static HandlerEntry entry(
      java.util.function.BiFunction<Ctx, StringValue, StringValue> handler) {
    return HandlerEntry.unary(HandlersTest.unary("a.v1.S/M"), handler::apply);
  }

  private static ByteString request() {
    return StringValue.of("hi").toByteString();
  }

  @Test
  void aHandlerRunsInTheTraceAndTheBaggageOfItsInvocationWhateverTheTracer() {
    Propagation noTracer = new Propagation(() -> OpenTelemetry.noop().getTracer("ostrel-sdk"));
    List<String> seen = new ArrayList<>();
    entry(
            (ctx, in) -> {
              seen.add(Span.current().getSpanContext().getTraceId());
              seen.add(Baggage.current().getEntryValue("user"));
              return in;
            })
        .run(noTracer, CTX, request(), new NoItems(), item -> {});
    assertEquals(List.of(TRACE, "ada"), seen);
  }

  @Test
  void aHandlerRunsInTheFlagsOfTheSpanOfItsInvocation() {
    Propagation noTracer = new Propagation(() -> OpenTelemetry.noop().getTracer("ostrel-sdk"));
    Ctx unsampled =
        Ctxs.of(
            Invoking.unary(1, "x")
                .setTrace(
                    TraceContext.newBuilder()
                        .setTraceparent("00-" + TRACE + "-" + PARENT + "-00")));
    List<Boolean> sampled = new ArrayList<>();
    entry(
            (ctx, in) -> {
              sampled.add(Span.current().getSpanContext().isSampled());
              return in;
            })
        .run(noTracer, unsampled, request(), new NoItems(), item -> {});
    assertEquals(List.of(false), sampled);
  }

  @Test
  void aHandlerRunsInAConsumerSpanUnderTheSpanOfItsInvocationThatEndsWhenItAnswers() {
    Recorded recorded = new Recorded();
    List<String> inside = new ArrayList<>();
    entry(
            (ctx, in) -> {
              inside.add(Span.current().getSpanContext().getSpanId());
              assertEquals(List.of(), recorded.exporter.getFinishedSpanItems());
              return in;
            })
        .run(recorded.propagation, CTX, request(), new NoItems(), item -> {});

    SpanData data = recorded.only();
    assertEquals(SpanKind.CONSUMER, data.getKind());
    assertEquals(TRACE, data.getTraceId());
    assertEquals(PARENT, data.getParentSpanId());
    assertEquals(List.of(data.getSpanId()), inside);
    assertEquals(StatusCode.UNSET, data.getStatus().getStatusCode());
  }

  @Test
  void aHandlerThatAnswersWithAnErrorLeavesAnErrorSpan() {
    Recorded recorded = new Recorded();
    HandlerEntry failing =
        HandlerEntry.unary(
            HandlersTest.unary("a.v1.S/M"),
            (ctx, in) -> {
              throw HandlerException.declared(new Oops("declared"));
            });
    failing.run(recorded.propagation, CTX, request(), new NoItems(), item -> {});
    assertEquals(StatusCode.ERROR, recorded.only().getStatus().getStatusCode());
  }

  @Test
  void aHandlerThatPanicsLeavesAnEndedErrorSpanAndTheRuntimeSeesThePanic() {
    Recorded recorded = new Recorded();
    HandlerEntry panicking =
        HandlerEntry.unary(
            HandlersTest.unary("a.v1.S/M"),
            (ctx, in) -> {
              throw new IllegalStateException("boom");
            });
    assertThrows(
        IllegalStateException.class,
        () -> panicking.run(recorded.propagation, CTX, request(), new NoItems(), item -> {}));
    assertEquals(StatusCode.ERROR, recorded.only().getStatus().getStatusCode());
  }

  @Test
  void aHandlerOfAnInvocationWithNoTraceStartsItsOwnTrace() {
    Recorded recorded = new Recorded();
    entry((ctx, in) -> in)
        .run(recorded.propagation, Ctxs.unary(), request(), new NoItems(), item -> {});
    assertFalse(recorded.only().getParentSpanContext().isValid());
  }

  private static final class NoItems implements ItemSource {
    @Override
    public Optional<ByteString> next() {
      return Optional.empty();
    }

    @Override
    public void close() {}
  }
}
