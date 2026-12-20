package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import io.opentelemetry.api.OpenTelemetry;
import io.opentelemetry.api.baggage.Baggage;
import io.opentelemetry.api.baggage.BaggageEntry;
import io.opentelemetry.api.baggage.BaggageEntryMetadata;
import io.opentelemetry.api.common.AttributeKey;
import io.opentelemetry.api.common.Attributes;
import io.opentelemetry.api.trace.Span;
import io.opentelemetry.api.trace.SpanBuilder;
import io.opentelemetry.api.trace.SpanContext;
import io.opentelemetry.api.trace.SpanKind;
import io.opentelemetry.api.trace.StatusCode;
import io.opentelemetry.api.trace.TraceFlags;
import io.opentelemetry.api.trace.TraceState;
import io.opentelemetry.api.trace.Tracer;
import io.opentelemetry.context.Context;
import io.opentelemetry.context.Scope;
import io.opentelemetry.sdk.testing.exporter.InMemorySpanExporter;
import io.opentelemetry.sdk.trace.SdkTracerProvider;
import io.opentelemetry.sdk.trace.data.SpanData;
import io.opentelemetry.sdk.trace.export.SimpleSpanProcessor;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.TimeUnit;
import org.junit.jupiter.api.Test;

/**
 * The W3C trace context between the OpenTelemetry context of the application and the header of a
 * call. Every expectation is read from the Rust SDK: where the context comes from, which strings go
 * out, when nothing goes, and what a handler's baggage does on its way to the next call.
 */
class PropagationTest {
  private static final String OP = "acme.orders.v1.Orders/Create";
  private static final String TRACE = "0af7651916cd43dd8448eb211c80319c";
  private static final String PARENT = "b7ad6b7169203331";
  private static final CallId CALL = CallId.parse(Frames.CALL);

  private final Propagation noTracer =
      new Propagation(() -> OpenTelemetry.noop().getTracer("ostrel-sdk"));

  private static SpanContext remote(int flags, String tracestate) {
    TraceState state = TraceState.getDefault();
    if (!tracestate.isEmpty()) {
      state = TraceState.builder().put("vendor", tracestate).build();
    }
    return SpanContext.createFromRemoteParent(
        TRACE, PARENT, TraceFlags.fromByte((byte) flags), state);
  }

  private static Context inRemoteSpan(int flags) {
    return Context.root().with(Span.wrap(remote(flags, "1")));
  }

  @SuppressWarnings("try")
  private static <T> T within(Context context, java.util.function.Supplier<T> work) {
    try (Scope ignored = context.makeCurrent()) {
      return work.get();
    }
  }

  private static TraceContext wire(String traceparent, String tracestate, String baggage) {
    return TraceContext.newBuilder()
        .setTraceparent(traceparent)
        .setTracestate(tracestate)
        .setBaggage(baggage)
        .build();
  }

  private static TraceContext invocationOf(String tracestate, String baggage) {
    return wire("00-" + TRACE + "-" + PARENT + "-01", tracestate, baggage);
  }

  private static Context withBaggage(Context context, String key, String value, String metadata) {
    return Baggage.fromContext(context).toBuilder()
        .put(key, value, BaggageEntryMetadata.create(metadata))
        .build()
        .storeInContext(context);
  }

  private static final class Recorded {
    final InMemorySpanExporter exporter = InMemorySpanExporter.create();
    final Propagation propagation;

    Recorded() {
      SdkTracerProvider provider =
          SdkTracerProvider.builder()
              .addSpanProcessor(SimpleSpanProcessor.create(exporter))
              .build();
      Tracer tracer = provider.get("ostrel-sdk");
      propagation = new Propagation(() -> tracer);
    }

    List<SpanData> finished() {
      return exporter.getFinishedSpanItems();
    }
  }

  // ------------------------------------------------------------------ which strings go out

  @Test
  void withNoValidSpanAndNoBaggageNoTraceContextAtAllIsSent() {
    assertEquals(Optional.empty(), noTracer.begin(OP).trace());
    assertEquals(Optional.empty(), noTracer.current());
  }

  @Test
  void anInvalidSpanInTheCurrentContextIsNoSpan() {
    Context context = Context.root().with(Span.getInvalid());
    assertEquals(Optional.empty(), within(context, () -> noTracer.begin(OP).trace()));
  }

  @Test
  void withBaggageAndNoValidSpanTheContextIsSentWithAnEmptyTraceparent() {
    Context context = withBaggage(Context.root(), "user", "ana", "");

    TraceContext sent = within(context, () -> noTracer.begin(OP).trace()).orElseThrow();

    assertEquals("", sent.getTraceparent());
    assertEquals("", sent.getTracestate());
    assertEquals("user=ana", sent.getBaggage());
  }

  @Test
  void withAValidSpanAndNoBaggageTheBaggageIsEmpty() {
    TraceContext sent = within(inRemoteSpan(1), () -> noTracer.begin(OP).trace()).orElseThrow();

    assertEquals("00-" + TRACE + "-" + PARENT + "-01", sent.getTraceparent());
    assertEquals("vendor=1", sent.getTracestate());
    assertEquals("", sent.getBaggage());
  }

  @Test
  void theFlagsOfTheSpanAreTheFlagsOfTheTraceparentAsTwoLowerCaseHexDigits() {
    for (int flags : new int[] {0, 1, 0x0a, 0xff}) {
      TraceContext sent =
          within(inRemoteSpan(flags), () -> noTracer.begin(OP).trace()).orElseThrow();
      assertEquals(
          "00-%s-%s-%02x".formatted(TRACE, PARENT, flags), sent.getTraceparent(), "" + flags);
    }
  }

  @Test
  void theVersionOfAnOutgoingTraceparentIsAlways00() {
    assertTrue(
        within(inRemoteSpan(1), () -> noTracer.begin(OP).trace())
            .orElseThrow()
            .getTraceparent()
            .startsWith("00-"));
  }

  @Test
  void theSpanAndTheBaggageAreBothSentWhenBothAreThere() {
    Context context = withBaggage(inRemoteSpan(1), "user", "ana", "");

    TraceContext sent = within(context, () -> noTracer.begin(OP).trace()).orElseThrow();

    assertEquals("00-" + TRACE + "-" + PARENT + "-01", sent.getTraceparent());
    assertEquals("user=ana", sent.getBaggage());
  }

  // ------------------------------------------------------------------ the no-SDK trap

  @Test
  void withNoSdkRegisteredTheContextTheApplicationHasIsPassedOnAsItIs() {
    TraceContext sent = within(inRemoteSpan(1), () -> noTracer.begin(OP).trace()).orElseThrow();

    assertEquals("00-" + TRACE + "-" + PARENT + "-01", sent.getTraceparent());
  }

  @Test
  void aTracerThatReturnsAnInvalidSpanLeavesTheIdsOfTheCurrentSpanInTheHeader() {
    Propagation invalid = new Propagation(InvalidSpans::new);

    TraceContext sent = within(inRemoteSpan(1), () -> invalid.begin(OP).trace()).orElseThrow();

    assertEquals("00-" + TRACE + "-" + PARENT + "-01", sent.getTraceparent());
    assertEquals("vendor=1", sent.getTracestate());
  }

  @Test
  void aTracerThatReturnsAnInvalidSpanAndNoCurrentSpanSendsNothing() {
    assertEquals(Optional.empty(), new Propagation(InvalidSpans::new).begin(OP).trace());
  }

  /** A tracer that has no provider behind it: every span it starts is the invalid one. */
  private static final class InvalidSpans implements Tracer {
    @Override
    public SpanBuilder spanBuilder(String spanName) {
      return new SpanBuilder() {
        @Override
        public SpanBuilder setParent(Context context) {
          return this;
        }

        @Override
        public SpanBuilder setNoParent() {
          return this;
        }

        @Override
        public SpanBuilder addLink(SpanContext spanContext) {
          return this;
        }

        @Override
        public SpanBuilder addLink(SpanContext spanContext, Attributes attributes) {
          return this;
        }

        @Override
        public SpanBuilder setAttribute(String key, String value) {
          return this;
        }

        @Override
        public SpanBuilder setAttribute(String key, long value) {
          return this;
        }

        @Override
        public SpanBuilder setAttribute(String key, double value) {
          return this;
        }

        @Override
        public SpanBuilder setAttribute(String key, boolean value) {
          return this;
        }

        @Override
        public <T> SpanBuilder setAttribute(AttributeKey<T> key, T value) {
          return this;
        }

        @Override
        public SpanBuilder setStartTimestamp(long startTimestamp, TimeUnit unit) {
          return this;
        }

        @Override
        public SpanBuilder setSpanKind(SpanKind spanKind) {
          return this;
        }

        @Override
        public Span startSpan() {
          return Span.getInvalid();
        }
      };
    }
  }

  // ------------------------------------------------------------------ the spans of a call

  @Test
  void aCallIsAClientSpanUnderTheCurrentSpanAndItsOwnContextIsWhatTheHeaderCarries() {
    Recorded recorded = new Recorded();
    Propagation.CallSpan span = within(inRemoteSpan(1), () -> recorded.propagation.begin(OP));

    TraceContext sent = span.trace().orElseThrow();
    span.finish(new Completion.Response(new byte[0]));

    SpanData data = recorded.finished().get(0);
    assertEquals("ostrel.call " + OP, data.getName());
    assertEquals(SpanKind.CLIENT, data.getKind());
    assertEquals(PARENT, data.getParentSpanId());
    assertEquals(TRACE, data.getTraceId());
    assertEquals("00-" + TRACE + "-" + data.getSpanId() + "-01", sent.getTraceparent());
    assertEquals("vendor=1", sent.getTracestate());
  }

  @Test
  void aCallWithNoCurrentSpanStartsATraceOfItsOwn() {
    Recorded recorded = new Recorded();
    Propagation.CallSpan span = recorded.propagation.begin(OP);

    TraceContext sent = span.trace().orElseThrow();
    span.finish(new Completion.Response(new byte[0]));

    SpanData data = recorded.finished().get(0);
    assertEquals("0000000000000000", data.getParentSpanId());
    assertEquals(
        "00-"
            + data.getTraceId()
            + "-"
            + data.getSpanId()
            + "-"
            + data.getSpanContext().getTraceFlags().asHex(),
        sent.getTraceparent(),
        "the flags are the span's own, whatever bits the tracer sets in them");
  }

  @Test
  void aCallSpanNamesTheSystemTheOpAndOnceAcceptedTheCall() {
    Recorded recorded = new Recorded();
    Propagation.CallSpan span = recorded.propagation.begin(OP);
    span.accepted(CALL);
    span.finish(new Completion.Response(new byte[0]));

    Attributes attributes = recorded.finished().get(0).getAttributes();
    assertEquals("ostrel", attributes.get(AttributeKey.stringKey("rpc.system")));
    assertEquals(OP, attributes.get(AttributeKey.stringKey("ostrel.op")));
    assertEquals(Frames.CALL, attributes.get(AttributeKey.stringKey("ostrel.call_id")));
  }

  @Test
  void aCallSpanThatWasNeverAcceptedNamesNoCall() {
    Recorded recorded = new Recorded();
    recorded.propagation.begin(OP).finish(new Completion.Response(new byte[0]));

    assertEquals(
        null,
        recorded.finished().get(0).getAttributes().get(AttributeKey.stringKey("ostrel.call_id")));
  }

  @Test
  void aCallSpanIsUnsetWhenTheCallWasAnswered() {
    Recorded recorded = new Recorded();
    recorded.propagation.begin(OP).finish(new Completion.Response(new byte[0]));

    assertEquals(StatusCode.UNSET, recorded.finished().get(0).getStatus().getStatusCode());
  }

  @Test
  void aCallSpanIsAnErrorWhenTheOpAnsweredWithADeclaredError() {
    Recorded recorded = new Recorded();
    DeclaredError declared =
        new DeclaredError("acme.orders.v1.OutOfStock", new byte[0], false, "", Executed.NO);
    recorded.propagation.begin(OP).finish(new Completion.Declared(declared));

    SpanData data = recorded.finished().get(0);
    assertEquals(StatusCode.ERROR, data.getStatus().getStatusCode());
    assertEquals("the op answered with a declared error", data.getStatus().getDescription());
  }

  @Test
  void aCallSpanIsAnErrorNamingTheCodeAndNeverTheDetailWhenTheCallFailed() {
    Recorded recorded = new Recorded();
    recorded
        .propagation
        .begin(OP)
        .finish(
            Completion.failed(new Interruption.InvalidRequest("a secret detail of the request")));

    String description = recorded.finished().get(0).getStatus().getDescription();
    assertTrue(description.startsWith("the call failed with "), description);
    assertFalse(description.contains("secret"), description);
  }

  @Test
  void aCallSpanEndsOnceWhateverHowManyTimesItIsFinished() {
    Recorded recorded = new Recorded();
    Propagation.CallSpan span = recorded.propagation.begin(OP);
    span.finish(new Completion.Response(new byte[0]));
    span.finish(Completion.failed(new Interruption.DeadlinePassed()));
    span.end();

    assertEquals(1, recorded.finished().size());
    assertEquals(StatusCode.UNSET, recorded.finished().get(0).getStatus().getStatusCode());
  }

  @Test
  void aCallSpanThatEndsWithoutAnAnswerIsEndedAndStaysUnset() {
    Recorded recorded = new Recorded();
    recorded.propagation.begin(OP).end();

    assertEquals(1, recorded.finished().size());
    assertEquals(StatusCode.UNSET, recorded.finished().get(0).getStatus().getStatusCode());
  }

  // ------------------------------------------------------------------ the first attach

  @Test
  void anAttachCarriesTheCurrentContextAsItIsAndStartsNoSpan() {
    Recorded recorded = new Recorded();
    Context context = withBaggage(inRemoteSpan(1), "user", "ana", "");

    TraceContext sent = within(context, recorded.propagation::current).orElseThrow();

    assertEquals("00-" + TRACE + "-" + PARENT + "-01", sent.getTraceparent());
    assertEquals("vendor=1", sent.getTracestate());
    assertEquals("user=ana", sent.getBaggage());
    assertEquals(List.of(), recorded.finished());
  }

  @Test
  void anAttachMadeWhereTheApplicationHasNoContextCarriesNone() {
    assertEquals(Optional.empty(), noTracer.current());
  }

  @Test
  void anAttachMadeWithOnlyBaggageCarriesAnEmptyTraceparent() {
    Context context = withBaggage(Context.root(), "user", "ana", "");

    TraceContext sent = within(context, noTracer::current).orElseThrow();

    assertEquals("", sent.getTraceparent());
    assertEquals("user=ana", sent.getBaggage());
  }

  // ------------------------------------------------------------------ the baggage that goes out

  @Test
  void theBaggageOfTheCurrentContextIsSentPercentEncodedAndSorted() {
    Context context =
        withBaggage(withBaggage(inRemoteSpan(1), "user", "ana maria", ""), "tier", "a,b=c", "");

    String sent = within(context, () -> noTracer.begin(OP).trace()).orElseThrow().getBaggage();

    assertEquals("tier=a%2Cb%3Dc,user=ana%20maria", sent);
  }

  @Test
  void aBaggageKeyIsSentAsItIsAndOneThatIsNotATokenIsNotSent() {
    Context context =
        withBaggage(
            withBaggage(withBaggage(Context.root(), "my.key-1", "v", ""), "bad key", "v", ""),
            "é",
            "v",
            "");

    String sent = within(context, () -> noTracer.begin(OP).trace()).orElseThrow().getBaggage();

    assertEquals("my.key-1=v", sent);
  }

  @Test
  void theMetadataOfAMemberIsItsPropertiesOnTheWire() {
    Context context = withBaggage(Context.root(), "user", "ana", "prop=1;other");

    String sent = within(context, () -> noTracer.begin(OP).trace()).orElseThrow().getBaggage();

    assertEquals("user=ana;prop=1;other", sent);
  }

  // ------------------------------------------------------------------ what a handler is in

  @Test
  void aHandlerIsInTheSpanOfItsCallerAndInItsBaggageWithTheMembersPropertiesKept() {
    Context handling =
        noTracer.handling(
            OP,
            Frames.CALL,
            HandlerTrace.of(invocationOf("vendor=1", "user=ana%20maria;p=1,tier=gold")));

    Span span = Span.fromContext(handling);
    assertEquals(TRACE, span.getSpanContext().getTraceId());
    assertEquals(PARENT, span.getSpanContext().getSpanId());
    BaggageEntry user = Baggage.fromContext(handling).asMap().get("user");
    assertEquals("ana maria", user.getValue());
    assertEquals("p=1", user.getMetadata().getValue());
    assertEquals("gold", Baggage.fromContext(handling).getEntryValue("tier"));
  }

  @Test
  void aHandlerSpanIsAConsumerSpanUnderTheAttemptSpanTheInvocationNames() {
    Recorded recorded = new Recorded();

    Context handling =
        recorded.propagation.handling(
            OP, Frames.CALL, HandlerTrace.of(invocationOf("vendor=1", "")));
    Span.fromContext(handling).end();

    SpanData data = recorded.finished().get(0);
    assertEquals("ostrel.handle " + OP, data.getName());
    assertEquals(SpanKind.CONSUMER, data.getKind());
    assertEquals(PARENT, data.getParentSpanId());
    assertEquals(TRACE, data.getTraceId());
    assertEquals(Frames.CALL, data.getAttributes().get(AttributeKey.stringKey("ostrel.call_id")));
    assertEquals("ostrel", data.getAttributes().get(AttributeKey.stringKey("rpc.system")));
    assertEquals(OP, data.getAttributes().get(AttributeKey.stringKey("ostrel.op")));
  }

  @Test
  void anInvocationWithNoUsableContextGetsAHandlerSpanOfATraceOfItsOwn() {
    Recorded recorded = new Recorded();
    for (HandlerTrace trace :
        List.of(HandlerTrace.none(), HandlerTrace.of(wire("not-a-traceparent", "", "")))) {
      Span.fromContext(recorded.propagation.handling(OP, Frames.CALL, trace)).end();
    }

    assertEquals(2, recorded.finished().size());
    for (SpanData data : recorded.finished()) {
      assertEquals("0000000000000000", data.getParentSpanId());
    }
  }

  @Test
  void aHandlerSpanIsNotAChildOfWhateverTheThreadWasIn() {
    Recorded recorded = new Recorded();

    Context handling =
        within(
            inRemoteSpan(1),
            () -> recorded.propagation.handling(OP, Frames.CALL, HandlerTrace.none()));
    Span.fromContext(handling).end();

    assertEquals("0000000000000000", recorded.finished().get(0).getParentSpanId());
  }

  @Test
  void withNoSdkAHandlerStillSeesTheContextOfItsCallerAndItsSpanIsTheCallers() {
    Context handling =
        noTracer.handling(OP, Frames.CALL, HandlerTrace.of(invocationOf("vendor=1", "tier=gold")));

    SpanContext seen = Span.fromContext(handling).getSpanContext();
    assertEquals(TRACE, seen.getTraceId());
    assertEquals(PARENT, seen.getSpanId());
    assertTrue(seen.isRemote());
    assertEquals("gold", Baggage.fromContext(handling).getEntryValue("tier"));
  }

  @Test
  void aTraceparentThatIsNotOneTheNodeWritesDropsTheWholeRemoteContextTracestateIncluded() {
    String[] bad = {
      "01-" + TRACE + "-" + PARENT + "-01",
      "00-" + TRACE + "-" + PARENT + "-01-extra",
      "00-" + TRACE.toUpperCase(java.util.Locale.ROOT) + "-" + PARENT + "-01",
      "00-1-1-1",
      "00-+af7651916cd43dd8448eb211c80319c-" + PARENT + "-01",
      "00-" + TRACE + "-" + PARENT + "-1",
      "00-" + TRACE + "-" + PARENT,
      "00-" + "0".repeat(32) + "-" + PARENT + "-01",
      "00-" + TRACE + "-" + "0".repeat(16) + "-01",
      ""
    };
    for (String traceparent : bad) {
      Context handling =
          noTracer.handling(OP, Frames.CALL, HandlerTrace.of(wire(traceparent, "vendor=1", "")));
      assertFalse(Span.fromContext(handling).getSpanContext().isValid(), traceparent);
      assertEquals(
          Optional.empty(), within(handling, () -> noTracer.begin(OP).trace()), traceparent);
    }
  }

  // ------------------------------------------------------------------ the baggage a handler
  // forwards

  private String forwardedBy(String received) {
    Context handling = noTracer.handling(OP, Frames.CALL, HandlerTrace.of(wire("", "", received)));
    return within(handling, () -> noTracer.begin(OP).trace())
        .map(TraceContext::getBaggage)
        .orElse("");
  }

  @Test
  void baggageAHandlerDidNotChangeIsSentOnExactlyAsItCame() {
    String header = "user=ana%2fmaria;prop=1;other,tier=gold ;p";
    assertEquals(header, forwardedBy(header));
  }

  @Test
  void membersTheDecoderDroppedAreStillForwardedWhileTheBaggageIsAsItCame() {
    String header = "a=1,not a member,d=%zz,e=5;x=y,b c=7";
    assertEquals(header, forwardedBy(header));
  }

  @Test
  void aHeaderIsForwardedAsItCameEvenWhenItsMembersAreInAnotherOrderThanTheyAreWrittenIn() {
    String header = "z=1,a=2";
    assertEquals(header, forwardedBy(header));
  }

  @Test
  void aHandlerThatPutsTheMembersItReceivedBackInAnotherOrderStillForwardsTheHeaderAsItCame() {
    Context handling =
        noTracer.handling(OP, Frames.CALL, HandlerTrace.of(wire("", "", "z=1, a=2")));
    Context rebuilt =
        Baggage.builder()
            .put("a", "2", BaggageEntryMetadata.empty())
            .put("z", "1", BaggageEntryMetadata.empty())
            .build()
            .storeInContext(handling);

    String sent = within(rebuilt, () -> noTracer.begin(OP).trace()).orElseThrow().getBaggage();

    assertEquals("z=1, a=2", sent);
  }

  @Test
  void baggageAHandlerChangedIsSentWithEveryMembersPropertiesAndTheDroppedMembersAreLost() {
    Context handling =
        noTracer.handling(
            OP, Frames.CALL, HandlerTrace.of(wire("", "", "user=ana;prop=1,junk,tier=gold")));
    Context changed = withBaggage(handling, "tier", "a b", "q=2");

    String sent = within(changed, () -> noTracer.begin(OP).trace()).orElseThrow().getBaggage();

    assertEquals("tier=a%20b;q=2,user=ana;prop=1", sent);
  }

  @Test
  void baggageAHandlerRemovedAMemberFromIsSentWithoutIt() {
    Context handling =
        noTracer.handling(
            OP, Frames.CALL, HandlerTrace.of(wire("", "", "user=ana;prop=1,tier=gold")));
    Context removed =
        Baggage.fromContext(handling).toBuilder().remove("tier").build().storeInContext(handling);

    String sent = within(removed, () -> noTracer.begin(OP).trace()).orElseThrow().getBaggage();

    assertEquals("user=ana;prop=1", sent);
  }

  @Test
  void baggageAHandlerChangedBackToWhatItReceivedIsForwardedAsItCame() {
    String header = "user=ana%2fmaria;prop=1,tier=gold ;p";
    Context handling = noTracer.handling(OP, Frames.CALL, HandlerTrace.of(wire("", "", header)));
    Context changed = withBaggage(handling, "extra", "1", "");
    Context restored =
        Baggage.fromContext(changed).toBuilder().remove("extra").build().storeInContext(changed);

    assertEquals(
        header, within(restored, () -> noTracer.begin(OP).trace()).orElseThrow().getBaggage());
  }

  @Test
  void aHandlerThatAddsToBaggageItNeverReceivedSendsOnlyWhatItAdded() {
    Context handling = noTracer.handling(OP, Frames.CALL, HandlerTrace.of(wire("", "", "")));
    Context added = withBaggage(handling, "user", "ana", "");

    assertEquals(
        "user=ana", within(added, () -> noTracer.begin(OP).trace()).orElseThrow().getBaggage());
  }

  @Test
  void aReceivedBaggageNothingChangedIsSentInTheAttachOfAHandlerToo() {
    String header = "user=ana%2fmaria;prop=1;other";
    Context handling = noTracer.handling(OP, Frames.CALL, HandlerTrace.of(wire("", "", header)));

    assertEquals(header, within(handling, noTracer::current).orElseThrow().getBaggage());
  }

  // ------------------------------------------------------------------ the trace state a handler
  // forwards

  @Test
  void aTraceStateIsForwardedAsItsMembersWithDuplicateKeysKeptInOrder() {
    Context handling =
        noTracer.handling(OP, Frames.CALL, HandlerTrace.of(invocationOf("vendor=1,a=1,a=2", "")));

    TraceContext sent = within(handling, () -> noTracer.begin(OP).trace()).orElseThrow();

    assertEquals("vendor=1,a=1,a=2", sent.getTracestate());
  }

  @Test
  void aTraceStateIsForwardedByACallMadeInsideTheHandlerSpanOfARealTracerToo() {
    Recorded recorded = new Recorded();
    Context handling =
        recorded.propagation.handling(
            OP, Frames.CALL, HandlerTrace.of(invocationOf("vendor=1,a=1,a=2", "")));

    TraceContext sent =
        within(handling, () -> recorded.propagation.begin(OP).trace()).orElseThrow();

    assertEquals("vendor=1,a=1,a=2", sent.getTracestate());
    assertEquals(TRACE, sent.getTraceparent().split("-", -1)[1]);
  }

  @Test
  void aTraceStateThatFailsToReadIsNoTraceStateAndTheSpanContextIsKept() {
    for (String broken : new String[] {"a=1,broken", "A=1", "a =1", "a=b=c"}) {
      Context handling =
          noTracer.handling(OP, Frames.CALL, HandlerTrace.of(invocationOf(broken, "")));

      TraceContext sent = within(handling, () -> noTracer.begin(OP).trace()).orElseThrow();

      assertEquals("", sent.getTracestate(), broken);
      assertEquals("00-" + TRACE + "-" + PARENT + "-01", sent.getTraceparent(), broken);
    }
  }

  @Test
  void aTraceStateInvalidPastItsThirtySecondMemberIsStillThereWithTheFirst32() {
    StringBuilder text = new StringBuilder();
    StringBuilder first32 = new StringBuilder();
    for (int index = 0; index < 32; index++) {
      String member = (index == 0 ? "" : ",") + "k" + index + "=v";
      text.append(member);
      first32.append(member);
    }
    text.append(",invalid");
    Context handling =
        noTracer.handling(OP, Frames.CALL, HandlerTrace.of(invocationOf(text.toString(), "")));

    assertEquals(
        first32.toString(),
        within(handling, () -> noTracer.begin(OP).trace()).orElseThrow().getTracestate());
  }

  /**
   * The declared divergence from the Rust SDK: once the application edits the received trace state
   * through the OpenTelemetry API, what is sent is OpenTelemetry's own header of it, which has lost
   * the duplicate key that the unedited state carries on.
   */
  @Test
  void
      aReceivedTraceStateTheApplicationAddedToIsSentAsOpenTelemetryHoldsItWithItsDuplicateKeyGone() {
    Context handling =
        noTracer.handling(OP, Frames.CALL, HandlerTrace.of(invocationOf("vendor=1,a=1,a=2", "")));
    SpanContext current = Span.fromContext(handling).getSpanContext();
    SpanContext edited =
        SpanContext.create(
            current.getTraceId(),
            current.getSpanId(),
            current.getTraceFlags(),
            current.getTraceState().toBuilder().put("z", "9").build());

    String sent =
        within(handling.with(Span.wrap(edited)), () -> noTracer.begin(OP).trace())
            .orElseThrow()
            .getTracestate();

    assertTrue(sent.contains("z=9") && sent.contains("vendor=1") && sent.contains("a=2"), sent);
    assertFalse(sent.contains("a=1"), sent);
  }

  @Test
  void aTraceStateTheApplicationChangedThroughTheApiIsTheOneThatIsSent() {
    Context handling =
        noTracer.handling(OP, Frames.CALL, HandlerTrace.of(invocationOf("vendor=1,a=1,a=2", "")));
    SpanContext current = Span.fromContext(handling).getSpanContext();
    SpanContext edited =
        SpanContext.create(
            current.getTraceId(),
            current.getSpanId(),
            current.getTraceFlags(),
            TraceState.builder().put("z", "9").build());
    Context changed = handling.with(Span.wrap(edited));

    TraceContext sent = within(changed, () -> noTracer.begin(OP).trace()).orElseThrow();

    assertEquals("z=9", sent.getTracestate());
  }

  @Test
  void theTraceStateOfASpanTheApplicationStartedIsSentAsItsHeader() {
    SpanContext own =
        SpanContext.create(
            TRACE, PARENT, TraceFlags.getSampled(), TraceState.builder().put("one", "1").build());
    Context context = Context.root().with(Span.wrap(own));

    TraceContext sent = within(context, () -> noTracer.begin(OP).trace()).orElseThrow();

    assertEquals("one=1", sent.getTracestate());
  }
}
