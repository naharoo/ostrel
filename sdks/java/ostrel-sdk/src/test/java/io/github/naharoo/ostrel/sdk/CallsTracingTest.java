package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import io.opentelemetry.api.OpenTelemetry;
import io.opentelemetry.api.baggage.Baggage;
import io.opentelemetry.api.baggage.BaggageEntryMetadata;
import io.opentelemetry.api.trace.Span;
import io.opentelemetry.api.trace.SpanContext;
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
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.function.Supplier;
import org.junit.jupiter.api.Test;

/**
 * The trace context of the application's current context on the headers of the calls the SDK sends:
 * the {@code Invoke} of a call and of every submission of it, the opening of a streaming call, the
 * first {@code Attach}, and the {@code Attach} that follows a break, which carries what the
 * original call sent and not what the application is in by then.
 */
class CallsTracingTest {
  private static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  private static final String OP = "acme.orders.v1.Orders/Create";
  private static final String TRACE = "0af7651916cd43dd8448eb211c80319c";
  private static final String PARENT = "b7ad6b7169203331";
  private static final String OTHER_TRACE = "4bf92f3577b34da6a3ce929d0e0e4736";
  private static final String OTHER_PARENT = "00f067aa0ba902b7";
  private static final Wait BACKOFF = Wait.named("sdk-resubmission-backoff");
  private static final Wait REATTACH_BACKOFF = Wait.named("sdk-reattach-backoff");
  private static final RpcStatus CLOSED = new RpcStatus(RpcCode.OK, "", true, false);

  private final ManualTime clock = ManualTime.startingAt(WALL);
  private final ScriptedRpcs rpcs = new ScriptedRpcs();
  private final NumberedTokens source = new NumberedTokens();
  private final Gateway gateway =
      new Gateway(
          rpcs,
          NumberedTokens.over(source, clock),
          Backoff.drawnBy(window -> window),
          clock.time(),
          Bounds.defaults());
  private final Calls calls =
      new Calls(gateway, new Propagation(() -> OpenTelemetry.noop().getTracer("ostrel-sdk")));

  private static Context in(String trace, String span) {
    return Context.root()
        .with(
            Span.wrap(
                SpanContext.createFromRemoteParent(
                    trace, span, TraceFlags.getSampled(), TraceState.getDefault())));
  }

  private static Context inBaggage(Context context, String key, String value) {
    return Baggage.fromContext(context).toBuilder()
        .put(key, value, BaggageEntryMetadata.empty())
        .build()
        .storeInContext(context);
  }

  @SuppressWarnings("try")
  private static <T> CompletableFuture<T> within(Context context, Supplier<T> work) {
    return Background.run(() -> {
      try (Scope ignored = context.makeCurrent()) {
        return work.get();
      }
    });
  }

  private static CallRequest unkeyed() {
    return CallRequest.of(OP, new byte[] {1});
  }

  private static CallRequest keyed() {
    return CallRequest.of(OP, new byte[] {1}).keyedByRequest();
  }

  private static Asking<Conversation> over(ScriptedConversation stream, long generation) {
    return ScriptedRpcs.answered(stream.conversation(new Generation(generation)), generation);
  }

  private static String traceparentOf(String trace, String span) {
    return "00-" + trace + "-" + span + "-01";
  }

  private Started.Running accepted(Context context, ScriptedConversation stream) {
    rpcs.willInvoke(over(stream, 1));
    return assertInstanceOf(
        Started.Running.class,
        Background.await(within(context, () -> calls.start(unkeyed(), Following.RESULT))));
  }

  // ------------------------------------------------------------------ the Invoke of a call

  @Test
  void aCallMadeInATraceCarriesItsContextInItsHeader() {
    rpcs.willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(within(in(TRACE, PARENT), () -> calls.start(unkeyed(), Following.RESULT)));

    TraceContext sent = rpcs.invokes().get(0).header().getTrace();
    assertEquals(traceparentOf(TRACE, PARENT), sent.getTraceparent());
    assertTrue(rpcs.invokes().get(0).header().hasTrace());
  }

  @Test
  void aCallMadeOutsideAnyTraceAndWithNoBaggageCarriesNoTraceContextAtAll() {
    rpcs.willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(within(Context.root(), () -> calls.start(unkeyed(), Following.RESULT)));

    assertFalse(rpcs.invokes().get(0).header().hasTrace());
  }

  @Test
  void aCallMadeWithOnlyBaggageCarriesATraceContextWithNoTraceparent() {
    rpcs.willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(
        within(
            inBaggage(Context.root(), "user", "ana maria"),
            () -> calls.start(unkeyed(), Following.RESULT)));

    TraceContext sent = rpcs.invokes().get(0).header().getTrace();
    assertTrue(rpcs.invokes().get(0).header().hasTrace());
    assertEquals("", sent.getTraceparent());
    assertEquals("user=ana%20maria", sent.getBaggage());
  }

  @Test
  void aCallMadeInATraceWithNoBaggageCarriesNoBaggage() {
    rpcs.willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(within(in(TRACE, PARENT), () -> calls.start(unkeyed(), Following.RESULT)));

    assertEquals("", rpcs.invokes().get(0).header().getTrace().getBaggage());
  }

  @Test
  void everySubmissionOfAKeyedCallCarriesTheTraceContextTheFirstOneDid() {
    rpcs.willInvoke(over(ScriptedConversation.open().end(CLOSED), 1))
        .willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 2));

    CompletableFuture<Started> starting =
        within(in(TRACE, PARENT), () -> calls.start(keyed(), Following.RESULT));
    clock.awaitPending(BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    Background.await(starting);

    assertEquals(2, rpcs.invokes().size());
    assertEquals(
        rpcs.invokes().get(0).header().getTrace(), rpcs.invokes().get(1).header().getTrace());
    assertEquals(
        traceparentOf(TRACE, PARENT), rpcs.invokes().get(1).header().getTrace().getTraceparent());
  }

  @Test
  void aSubmissionThatCarriesWhatIsLeftOfTheTimeoutCarriesTheTraceContextToo() {
    ScriptedConversation first = ScriptedConversation.open();
    rpcs.willInvoke(over(first, 1))
        .willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 2));

    CompletableFuture<Started> starting =
        within(
            inBaggage(in(TRACE, PARENT), "user", "ana"),
            () -> calls.start(keyed().timeout(Duration.ofSeconds(30)), Following.RESULT));
    clock.awaitPending(Wait.named("sdk-call-deadline"), Moment.afterStart(Duration.ofSeconds(30)));
    clock.advance(Duration.ofSeconds(4));
    first.end(CLOSED);
    clock.awaitPending(BACKOFF, Moment.afterStart(Duration.ofMillis(4_100)));
    clock.advance(Duration.ofMillis(100));
    Background.await(starting);

    CallHeader second = rpcs.invokes().get(1).header();
    assertEquals(Frames.duration(Duration.ofMillis(25_900)), second.getTimeout());
    assertEquals(rpcs.invokes().get(0).header().getTrace(), second.getTrace());
    assertEquals("user=ana", second.getTrace().getBaggage());
  }

  @Test
  void theTraceOfOneCallIsNotTheTraceOfTheNextCallOfTheSameRequest() {
    CallRequest request = unkeyed();
    rpcs.willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 1))
        .willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 2));

    Background.await(within(in(TRACE, PARENT), () -> calls.start(request, Following.RESULT)));
    Background.await(
        within(in(OTHER_TRACE, OTHER_PARENT), () -> calls.start(request, Following.RESULT)));

    assertEquals(
        traceparentOf(OTHER_TRACE, OTHER_PARENT),
        rpcs.invokes().get(1).header().getTrace().getTraceparent());
  }

  // ------------------------------------------------------------------ the opening of a streaming
  // call

  @Test
  void theOpeningOfAStreamingCallCarriesTheTraceContextLikeACallDoes() {
    rpcs.willInvokeStreaming(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(
        within(
            in(TRACE, PARENT),
            () -> calls.openStreaming(CallRequest.opening(OP, CallOptions.none()))));

    assertEquals(
        traceparentOf(TRACE, PARENT),
        rpcs.streamings().get(0).header().getTrace().getTraceparent());
  }

  @Test
  void theOpeningOfAStreamingCallMadeOutsideAnyTraceCarriesNone() {
    rpcs.willInvokeStreaming(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(
        within(
            Context.root(),
            () -> calls.openStreaming(CallRequest.opening(OP, CallOptions.none()))));

    assertFalse(rpcs.streamings().get(0).header().hasTrace());
  }

  // ------------------------------------------------------------------ the first Attach

  @Test
  void theFirstAttachCarriesTheCurrentContextAsItIs() {
    rpcs.willAttach(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(
        within(
            inBaggage(in(TRACE, PARENT), "user", "ana"),
            () ->
                calls.attach(
                    CallId.parse(Frames.CALL),
                    Optional.empty(),
                    Optional.empty(),
                    Following.RESULT)));

    TraceContext sent = rpcs.attaches().get(0).header().getTrace();
    assertEquals(traceparentOf(TRACE, PARENT), sent.getTraceparent());
    assertEquals("user=ana", sent.getBaggage());
  }

  @Test
  void anAttachMadeOutsideAnyTraceCarriesNoTraceContext() {
    rpcs.willAttach(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(
        within(
            Context.root(),
            () ->
                calls.attach(
                    CallId.parse(Frames.CALL),
                    Optional.empty(),
                    Optional.empty(),
                    Following.RESULT)));

    assertFalse(rpcs.attaches().get(0).header().hasTrace());
  }

  @Test
  void anAttachMadeWithOnlyBaggageCarriesATraceContextWithNoTraceparent() {
    rpcs.willAttach(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(
        within(
            inBaggage(Context.root(), "user", "ana"),
            () ->
                calls.attach(
                    CallId.parse(Frames.CALL),
                    Optional.empty(),
                    Optional.empty(),
                    Following.RESULT)));

    TraceContext sent = rpcs.attaches().get(0).header().getTrace();
    assertEquals("", sent.getTraceparent());
    assertEquals("user=ana", sent.getBaggage());
  }

  // ------------------------------------------------------------------ the Attach after a break

  @Test
  void aReAttachCarriesTheTraceTheOriginalCallSentAndNotTheContextTheApplicationIsInByThen() {
    ScriptedConversation stream = ScriptedConversation.open().push(Frames.accepted());
    Started.Running running = accepted(inBaggage(in(TRACE, PARENT), "user", "ana"), stream);
    rpcs.willAttach(
        over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("done")), 2));
    stream.end(CLOSED);

    CompletableFuture<Completion> result =
        within(
            inBaggage(in(OTHER_TRACE, OTHER_PARENT), "tenant", "other"),
            () -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    Background.await(result);

    TraceContext reattached = rpcs.attaches().get(0).header().getTrace();
    assertEquals(rpcs.invokes().get(0).header().getTrace(), reattached);
    assertEquals(traceparentOf(TRACE, PARENT), reattached.getTraceparent());
    assertEquals("user=ana", reattached.getBaggage());
  }

  @Test
  void aReAttachCarriesTheSpanOfTheCallAndNotTheSpanTheApplicationWasInWhenItStartedIt() {
    Recorded recorded = new Recorded();
    ScriptedConversation stream = ScriptedConversation.open().push(Frames.accepted());
    recorded.rpcs.willInvoke(over(stream, 1));
    recorded.rpcs.willAttach(
        over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("done")), 2));
    Started.Running running =
        assertInstanceOf(
            Started.Running.class,
            Background.await(
                within(
                    in(TRACE, PARENT), () -> recorded.calls.start(unkeyed(), Following.RESULT))));
    stream.end(CLOSED);

    CompletableFuture<Completion> result =
        Background.run(() -> running.running().result(report -> {}));
    recorded.clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    recorded.clock.advance(Duration.ofMillis(100));
    Background.await(result);

    String callSpan = recorded.finished().get(0).getSpanId();
    assertEquals(
        traceparentOf(TRACE, callSpan),
        recorded.rpcs.attaches().get(0).header().getTrace().getTraceparent());
  }

  @Test
  void aReAttachOfACallThatSentNoTraceContextCarriesNoneWhateverTheApplicationIsInByThen() {
    ScriptedConversation stream = ScriptedConversation.open().push(Frames.accepted());
    Started.Running running = accepted(Context.root(), stream);
    rpcs.willAttach(
        over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("done")), 2));
    stream.end(CLOSED);

    CompletableFuture<Completion> result =
        within(in(OTHER_TRACE, OTHER_PARENT), () -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    Background.await(result);

    assertFalse(rpcs.attaches().get(0).header().hasTrace());
  }

  @Test
  void everyReAttachOfOneCallCarriesTheSameTrace() {
    ScriptedConversation first = ScriptedConversation.open().push(Frames.accepted());
    Started.Running running = accepted(in(TRACE, PARENT), first);
    ScriptedConversation second = ScriptedConversation.open().push(Frames.accepted());
    rpcs.willAttach(over(second, 2))
        .willAttach(
            over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("late")), 3));
    first.end(CLOSED);

    CompletableFuture<Completion> result =
        within(in(OTHER_TRACE, OTHER_PARENT), () -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    rpcs.awaitAttaches(1);
    second.end(CLOSED);
    clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(300)));
    clock.advance(Duration.ofMillis(200));
    Background.await(result);

    assertEquals(2, rpcs.attaches().size());
    for (ScriptedRpcs.Attached attached : rpcs.attaches()) {
      assertEquals(traceparentOf(TRACE, PARENT), attached.header().getTrace().getTraceparent());
    }
  }

  @Test
  void aReAttachOfACallThatWasFirstAttachedToCarriesTheContextTheAttachSent() {
    ScriptedConversation stream = ScriptedConversation.open().push(Frames.accepted());
    rpcs.willAttach(over(stream, 1))
        .willAttach(
            over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("done")), 2));
    Started.Running running =
        assertInstanceOf(
            Started.Running.class,
            Background.await(
                within(
                    in(TRACE, PARENT),
                    () ->
                        calls.attach(
                            CallId.parse(Frames.CALL),
                            Optional.empty(),
                            Optional.empty(),
                            Following.RESULT))));
    stream.end(CLOSED);

    CompletableFuture<Completion> result =
        within(in(OTHER_TRACE, OTHER_PARENT), () -> running.running().result(report -> {}));
    clock.awaitPending(REATTACH_BACKOFF, Moment.afterStart(Duration.ofMillis(100)));
    clock.advance(Duration.ofMillis(100));
    Background.await(result);

    assertEquals(
        traceparentOf(TRACE, PARENT), rpcs.attaches().get(1).header().getTrace().getTraceparent());
  }

  // ------------------------------------------------------------------ the span of a call

  private static final class Recorded {
    final InMemorySpanExporter exporter = InMemorySpanExporter.create();
    final ManualTime clock = ManualTime.startingAt(WALL);
    final ScriptedRpcs rpcs = new ScriptedRpcs();
    final Calls calls;

    Recorded() {
      Tracer tracer =
          SdkTracerProvider.builder()
              .addSpanProcessor(SimpleSpanProcessor.create(exporter))
              .build()
              .get("ostrel-sdk");
      calls =
          new Calls(
              new Gateway(
                  rpcs,
                  NumberedTokens.over(new NumberedTokens(), clock),
                  Backoff.drawnBy(window -> window),
                  clock.time(),
                  Bounds.defaults()),
              new Propagation(() -> tracer));
    }

    List<SpanData> finished() {
      return exporter.getFinishedSpanItems();
    }
  }

  @Test
  void theSpanOfACallThatIsWaitedOnEndsWhenItsResultIsRead() {
    Recorded recorded = new Recorded();
    ScriptedConversation stream = ScriptedConversation.open().push(Frames.accepted());
    recorded.rpcs.willInvoke(over(stream, 1));
    CompletableFuture<Completion> calling =
        within(in(TRACE, PARENT), () -> recorded.calls.call(unkeyed(), report -> {}));
    stream.awaitReaderWaiting();

    assertEquals(List.of(), recorded.finished(), "the node accepted the call and has not answered");
    stream.push(Frames.ok("x"));
    Background.await(calling);

    assertEquals(1, recorded.finished().size());
    SpanData data = recorded.finished().get(0);
    assertEquals(StatusCode.UNSET, data.getStatus().getStatusCode());
    assertEquals(
        Frames.CALL,
        data.getAttributes()
            .get(io.opentelemetry.api.common.AttributeKey.stringKey("ostrel.call_id")));
    assertEquals(
        traceparentOf(TRACE, data.getSpanId()),
        recorded.rpcs.invokes().get(0).header().getTrace().getTraceparent());
  }

  @Test
  void theSpanOfACallThatFailsWhenWaitedOnEndsAsAnErrorWhenItsResultIsRead() {
    Recorded recorded = new Recorded();
    recorded.rpcs.willInvoke(
        over(
            ScriptedConversation.open()
                .push(
                    Frames.accepted(),
                    Frames.failed(
                        io.github.naharoo.ostrel.sdk.wire.OutcomeCode.UNAVAILABLE,
                        io.github.naharoo.ostrel.sdk.wire.Executed.UNKNOWN)),
            1));

    Background.await(Background.run(() -> recorded.calls.call(unkeyed(), report -> {})));

    assertEquals(1, recorded.finished().size());
    assertEquals(StatusCode.ERROR, recorded.finished().get(0).getStatus().getStatusCode());
  }

  @Test
  void theSpanOfACallThatIsStartedEndsOnceTheNodeAcceptedItAndNamesTheCall() {
    Recorded recorded = new Recorded();
    recorded.rpcs.willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(
        within(in(TRACE, PARENT), () -> recorded.calls.start(unkeyed(), Following.RESULT)));

    assertEquals(1, recorded.finished().size());
    SpanData data = recorded.finished().get(0);
    assertEquals(StatusCode.UNSET, data.getStatus().getStatusCode());
    assertEquals(
        Frames.CALL,
        data.getAttributes()
            .get(io.opentelemetry.api.common.AttributeKey.stringKey("ostrel.call_id")));
  }

  @Test
  void theSpanOfABroadcastThatIsStartedEndsOnceTheNodeAcceptedIt() {
    Recorded recorded = new Recorded();
    recorded.rpcs.willInvoke(over(ScriptedConversation.open().push(Frames.accepted()), 1));

    Background.await(Background.run(() -> recorded.calls.start(unkeyed(), Following.BRANCHES)));

    assertEquals(1, recorded.finished().size());
  }

  @Test
  void theSpanOfACallThatEndedBeforeItWasAcceptedEndsWithAnErrorAtOnce() {
    Recorded recorded = new Recorded();
    recorded.rpcs.willInvoke(over(ScriptedConversation.open().end(CLOSED), 1));

    Started started =
        Background.await(Background.run(() -> recorded.calls.start(unkeyed(), Following.RESULT)));

    assertInstanceOf(Started.Finished.class, started);
    assertEquals(1, recorded.finished().size());
    assertEquals(StatusCode.ERROR, recorded.finished().get(0).getStatus().getStatusCode());
  }

  @Test
  void theSpanOfAStreamingCallThatCouldNotBeOpenedEndsWithAnError() {
    Recorded recorded = new Recorded();
    recorded.rpcs.willInvokeStreaming(over(ScriptedConversation.open().end(CLOSED), 1));

    Background.await(
        Background.run(
            () -> recorded.calls.openStreaming(CallRequest.opening(OP, CallOptions.none()))));

    assertEquals(1, recorded.finished().size());
    assertEquals(StatusCode.ERROR, recorded.finished().get(0).getStatus().getStatusCode());
  }

  @Test
  void theSpanOfAStreamingCallThatTheGatewayRefusedBeforeAnyStreamEndsWithAnError() {
    Recorded recorded = new Recorded();
    recorded.rpcs.willInvokeStreaming(
        ScriptedRpcs.failed(new RpcStatus(RpcCode.UNAVAILABLE, "down", false, true), 1));

    Background.await(
        Background.run(
            () -> recorded.calls.openStreaming(CallRequest.opening(OP, CallOptions.none()))));

    assertEquals(1, recorded.finished().size());
    assertEquals(StatusCode.ERROR, recorded.finished().get(0).getStatus().getStatusCode());
  }

  @Test
  void theSpanOfAStreamingCallEndsWhenTheCallDoes() {
    Recorded recorded = new Recorded();
    recorded.rpcs.willInvokeStreaming(
        over(ScriptedConversation.open().push(Frames.accepted(), Frames.ok("")), 1));
    Either<StreamingCall.Opened, Failure> opened =
        Background.await(
            Background.run(
                () -> recorded.calls.openStreaming(CallRequest.opening(OP, CallOptions.none()))));
    StreamingCall call =
        StreamingCall.start(
            ((Either.Left<StreamingCall.Opened, Failure>) opened).value(),
            StreamingCall.Pattern.REQUEST_STREAM);

    assertEquals(
        StreamingCall.Taken.End.class, Background.await(Background.run(call::next)).getClass());

    assertEquals(1, recorded.finished().size());
    assertEquals(StatusCode.UNSET, recorded.finished().get(0).getStatus().getStatusCode());
  }
}
