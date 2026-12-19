package io.github.naharoo.ostrel.sdk;

import static io.github.naharoo.ostrel.sdk.StreamingFixture.cancel;
import static io.github.naharoo.ostrel.sdk.StreamingFixture.credits;
import static io.github.naharoo.ostrel.sdk.StreamingFixture.halfClose;
import static io.github.naharoo.ostrel.sdk.StreamingFixture.item;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import com.google.protobuf.MessageLite;
import com.google.protobuf.StringValue;
import io.github.naharoo.ostrel.sdk.wire.CallState;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import java.lang.reflect.Proxy;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.NoSuchElementException;
import java.util.Optional;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.jupiter.api.Test;

/**
 * The handles a stub reads and writes a streaming call through: what each says to the caller, what
 * it writes, and that an item is serialised once.
 */
class StreamHandlesTest {
  private static final String ID = "t.Svc/Echo";

  private final StreamingFixture fixture = new StreamingFixture();
  private final Ostrel ostrel = new Ostrel(fixture.calls, () -> {});

  private static Op<StringValue, StringValue, Oops> requestStream() {
    return Op.requestStream(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private static Op<StringValue, StringValue, Oops> streamRequest() {
    return Op.streamRequest(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private static Op<StringValue, StringValue, Oops> channel() {
    return Op.channel(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private static String wire(String value) {
    return new String(StringValue.of(value).toByteArray(), StandardCharsets.UTF_8);
  }

  private static ByteString bytes(String value) {
    return StringValue.of(value).toByteString();
  }

  private static <T> T read(java.util.function.Supplier<T> work) {
    return Background.await(Background.run(work));
  }

  private static List<String> drain(Incoming<StringValue> items) {
    return read(() -> {
      List<String> seen = new ArrayList<>();
      while (items.hasNext()) {
        seen.add(items.next().getValue());
      }
      return seen;
    });
  }

  private ServerStream<StringValue> watch(ScriptedConversation script) {
    fixture.willOpen(script);
    return ostrel.requestStream(requestStream(), StringValue.of("go"), CallOptions.none());
  }

  // ------------------------------------------------------------------ a request-stream

  @Test
  void aRequestStreamIsOpenedWithItsRequestInTheHeaderAndYieldsItsItemsInOrderUntilItEnds() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0)
            .push(Frames.item(1, wire("a")), Frames.item(2, wire("b")), Frames.ok(""));

    ServerStream<StringValue> items = watch(script);

    assertEquals(List.of("a", "b"), drain(items));
    assertEquals(CallId.parse(Frames.CALL), items.callId());
    assertEquals(bytes("go"), fixture.rpcs.streamings().get(0).header().getPayload());
    assertEquals(ID, fixture.rpcs.streamings().get(0).header().getOp());
    assertFalse(read(items::hasNext));
  }

  @Test
  void anItemIsGrantedBackWhenItIsTakenAndTheIteratorNeverReadsAheadOfTheCaller() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0).push(Frames.item(1, wire("a")), Frames.item(2, wire("b")));
    ServerStream<StringValue> items = watch(script);
    script.awaitReaderWaiting();
    assertEquals(List.of(), script.written());

    assertEquals("a", read(items::next).getValue());

    assertEquals(List.of(credits(1, 3)), script.written());
  }

  @Test
  void aRequestStreamThatEndedInAnErrorTheOpDeclaresThrowsItOnceAfterTheItemsAndThenEnds() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0)
            .push(Frames.item(1, wire("a")), Frames.appError(Oops.TYPE, wire("broken")));
    ServerStream<StringValue> items = watch(script);

    assertEquals("a", read(items::next).getValue());
    CallException failed = assertThrows(CallException.class, () -> read(items::hasNext));

    assertEquals(OutcomeCode.APP_ERROR, failed.code());
    assertEquals(Optional.of(new Oops("broken")), failed.declared(Oops::decode));
    assertEquals(Optional.of(CallId.parse(Frames.CALL)), failed.callId());
    assertFalse(read(items::hasNext));
    assertThrows(NoSuchElementException.class, () -> read(items::next));
  }

  @Test
  void aRequestStreamThatEndedInAnyOtherOutcomeThrowsThatOutcomeOnce() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0)
            .push(
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.RESPONDER_FAILED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.YES));
    ServerStream<StringValue> items = watch(script);

    CallException failed = assertThrows(CallException.class, () -> read(items::hasNext));

    assertEquals(OutcomeCode.RESPONDER_FAILED, failed.code());
    assertEquals(Executed.YES, failed.executed());
    assertFalse(read(items::hasNext));
  }

  @Test
  void anItemThatDoesNotDecodeThrowsAnInvalidResponseFromNextAndTheStreamGoesOn() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0)
            .push(Frames.item(1, "ÿÿ"), Frames.item(2, wire("b")), Frames.ok(""));
    ServerStream<StringValue> items = watch(script);

    assertTrue(read(items::hasNext));
    CallException failed = assertThrows(CallException.class, () -> read(items::next));

    assertEquals(OutcomeCode.INTERNAL, failed.code());
    assertEquals("INVALID_RESPONSE", failed.detailCode());
    assertEquals(Executed.YES, failed.executed());
    assertEquals(List.of("b"), drain(items));
  }

  @Test
  void theItemsAreAJavaStreamToo() {
    ScriptedConversation script =
        StreamingFixture.accepting(0, 0)
            .push(Frames.item(1, wire("a")), Frames.item(2, wire("b")), Frames.ok(""));
    ServerStream<StringValue> items = watch(script);

    List<String> seen =
        read(() ->
            items.stream()
                .map(StringValue::getValue)
                .collect(java.util.stream.Collectors.toList()));

    assertEquals(List.of("a", "b"), seen);
  }

  @Test
  void aRequestStreamThatBreaksEndsInterruptedAndNothingIsStartedAgain() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0).push(Frames.item(1, wire("a")));
    ServerStream<StringValue> items = watch(script);
    assertEquals("a", read(items::next).getValue());

    script.end(new RpcStatus(RpcCode.UNAVAILABLE, "draining", true, false));
    CallException failed = assertThrows(CallException.class, () -> read(items::hasNext));

    assertEquals(OutcomeCode.STREAM_INTERRUPTED, failed.code());
    assertEquals(Executed.UNKNOWN, failed.executed());
    assertEquals(1, fixture.rpcs.streamings().size());
    assertEquals(List.of(), fixture.rpcs.attaches());
  }

  @Test
  void aStreamIsStoppedByClosingItWhichWritesNothingAndClosesTheStreamOnce() {
    ScriptedConversation script = StreamingFixture.accepting(0, 0);
    ServerStream<StringValue> items = watch(script);

    items.close();
    items.close();

    assertEquals(1, script.closes());
    assertEquals(List.of(), script.written());
  }

  @Test
  void aCallThatTheNodeRefusedAtAdmissionThrowsFromTheEntryPoint() {
    fixture.willOpen(
        ScriptedConversation.open()
            .push(
                Frames.failed(
                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.REJECTED,
                    io.github.naharoo.ostrel.sdk.wire.Executed.NO)));

    CallException failed =
        assertThrows(
            CallException.class,
            () -> ostrel.requestStream(requestStream(), StringValue.of("go"), CallOptions.none()));

    assertEquals(OutcomeCode.REJECTED, failed.code());
    assertEquals(Executed.NO, failed.executed());
  }

  @Test
  void aServerStreamIsCancelledByTheCancelRpcWithTheReasonAndAnswersWhereTheCallStands() {
    ServerStream<StringValue> items = watch(StreamingFixture.accepting(0, 0));
    fixture.rpcs.willCancel(
        ScriptedRpcs.answered(
            CallStatus.newBuilder()
                .setCallId(Frames.CALL)
                .setOp(ID)
                .setState(CallState.RUNNING)
                .setCancelRequested(true)
                .build(),
            1));

    CallSnapshot snapshot = items.cancel("stop");

    assertTrue(snapshot.cancelRequested());
    assertEquals("stop", fixture.rpcs.cancels().get(0).getReason());
    assertEquals(Frames.CALL, fixture.rpcs.cancels().get(0).getCallId());
  }

  // ------------------------------------------------------------------ a stream-request

  private ClientStream<StringValue, StringValue> upload(ScriptedConversation script) {
    fixture.willOpen(script);
    return ostrel.streamRequest(streamRequest(), CallOptions.none());
  }

  @Test
  void aStreamRequestIsOpenedWithNoPayloadAndItsItemsAreWrittenAsTheBytesTheyAreOnce() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    ClientStream<StringValue, StringValue> sync = upload(script);

    sync.send(StringValue.of("a"));
    sync.send(StringValue.of("bb"));

    assertFalse(fixture.rpcs.streamings().get(0).header().hasPayload());
    assertEquals(
        List.of(
            item(1, new String(bytes("a").toByteArray(), StandardCharsets.UTF_8)),
            item(2, new String(bytes("bb").toByteArray(), StandardCharsets.UTF_8))),
        script.written());
    assertEquals(CallId.parse(Frames.CALL), sync.callId());
  }

  @Test
  void aFirstItemTravelsInTheHeaderAsItemOne() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    fixture.willOpen(script);

    ClientStream<StringValue, StringValue> sync =
        ostrel.streamRequest(streamRequest(), CallOptions.none(), StringValue.of("first"));
    sync.send(StringValue.of("b"));

    assertEquals(bytes("first"), fixture.rpcs.streamings().get(0).header().getPayload());
    assertEquals(
        List.of(item(2, new String(bytes("b").toByteArray(), StandardCharsets.UTF_8))),
        script.written());
  }

  @Test
  void theResponseOfAStreamRequestIsDecodedWhenTheCallEndsOk() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    ClientStream<StringValue, StringValue> sync = upload(script);
    sync.halfClose();

    script.push(Frames.ok(wire("digest")));

    assertEquals("digest", read(sync::response).getValue());
    assertEquals(List.of(halfClose(1)), script.written());
  }

  @Test
  void aStreamRequestThatEndedInAnErrorThrowsItFromResponse() {
    ScriptedConversation script =
        StreamingFixture.accepting(2, 100).push(Frames.appError(Oops.TYPE, wire("no")));
    ClientStream<StringValue, StringValue> sync = upload(script);

    CallException failed = assertThrows(CallException.class, () -> read(sync::response));

    assertEquals(Optional.of(new Oops("no")), failed.declared(Oops::decode));
  }

  @Test
  void
      closingAClientStreamThatWasNotHalfClosedAbandonsTheSenderWithTheReasonAndLeavesTheResponse() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    ClientStream<StringValue, StringValue> sync = upload(script);

    sync.close();
    sync.close();

    assertEquals(List.of(cancel("the sender was dropped before it was closed")), script.written());
    assertEquals(0, script.closes());
    SendException refused = assertThrows(SendException.class, () -> sync.send(StringValue.of("x")));
    assertEquals(SendException.Kind.SENDER_CLOSED, refused.kind());
  }

  @Test
  void closingAClientStreamThatWasHalfClosedWritesNothingMore() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    ClientStream<StringValue, StringValue> sync = upload(script);
    sync.halfClose();

    sync.close();

    assertEquals(List.of(halfClose(1)), script.written());
  }

  @Test
  void anItemOverTheWindowIsRefusedAndAClientStreamIsCancelledByTheCancelRpc() {
    ScriptedConversation script = StreamingFixture.accepting(2, 3);
    ClientStream<StringValue, StringValue> sync = upload(script);
    fixture.rpcs.willCancel(
        ScriptedRpcs.answered(
            CallStatus.newBuilder()
                .setCallId(Frames.CALL)
                .setOp(ID)
                .setState(CallState.RUNNING)
                .build(),
            1));

    SendException refused =
        assertThrows(SendException.class, () -> sync.send(StringValue.of("abcdef")));
    sync.cancel("changed my mind");

    assertEquals(SendException.Kind.LARGER_THAN_THE_WINDOW, refused.kind());
    assertEquals("changed my mind", fixture.rpcs.cancels().get(0).getReason());
  }

  // ------------------------------------------------------------------ a channel

  @Test
  void aChannelReadsWhatItIsSentAndWritesWhatItSendsAndClosesItsSenderWithoutEndingWhatItReads() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    fixture.willOpen(script);
    BidiStream<StringValue, StringValue> chat = ostrel.channel(channel(), CallOptions.none());

    chat.send(StringValue.of("x"));
    script.push(Frames.item(1, wire("why")));
    assertEquals("why", read(chat::next).getValue());
    chat.halfClose();
    script.push(Frames.item(2, wire("more")), Frames.ok(""));

    assertEquals(List.of("more"), drain(chat));
    assertEquals(
        List.of(
            item(1, new String(bytes("x").toByteArray(), StandardCharsets.UTF_8)),
            credits(1, 5),
            halfClose(2),
            credits(1, 6)),
        script.written());
  }

  @Test
  void aChannelWithAFirstItemCarriesItInTheHeader() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    fixture.willOpen(script);

    BidiStream<StringValue, StringValue> chat =
        ostrel.channel(channel(), CallOptions.none(), StringValue.of("hello"));

    assertEquals(bytes("hello"), fixture.rpcs.streamings().get(0).header().getPayload());
    assertEquals(CallId.parse(Frames.CALL), chat.callId());
  }

  @Test
  void closingAChannelAbandonsItsSenderAndStopsReading() {
    ScriptedConversation script = StreamingFixture.accepting(2, 100);
    fixture.willOpen(script);
    BidiStream<StringValue, StringValue> chat = ostrel.channel(channel(), CallOptions.none());

    chat.close();

    assertEquals(List.of(cancel("the sender was dropped before it was closed")), script.written());
    assertEquals(1, script.closes());
  }

  // ------------------------------------------------------------------ one serialisation

  /** A message whose bytes differ at every serialisation, as a map's would. */
  private static final class Drifting {
    final AtomicInteger serialisations = new AtomicInteger();

    MessageLite message() {
      return (MessageLite)
          Proxy.newProxyInstance(
              MessageLite.class.getClassLoader(),
              new Class<?>[] {MessageLite.class},
              (proxy, method, arguments) ->
                  switch (method.getName()) {
                    case "toByteString" ->
                        ByteString.copyFromUtf8("drift-" + serialisations.incrementAndGet());
                    case "toByteArray" ->
                        ("drift-" + serialisations.incrementAndGet())
                            .getBytes(StandardCharsets.UTF_8);
                    case "getSerializedSize" -> 7;
                    case "writeTo" -> throw new AssertionError("an item is written by its bytes");
                    default -> throw new UnsupportedOperationException(method.getName());
                  });
    }
  }

  @SuppressWarnings("unchecked")
  private static Op<MessageLite, StringValue, Oops> driftingUpload() {
    return Op.streamRequest(
        ID,
        "h",
        "t",
        (com.google.protobuf.Parser<MessageLite>)
            (com.google.protobuf.Parser<?>) StringValue.parser(),
        StringValue.parser(),
        Oops::decode);
  }

  @Test
  void anItemIsSerialisedExactlyOnceAndWrittenAsTheBytesThatSerialisationGave() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100);
    fixture.willOpen(script);
    ClientStream<MessageLite, StringValue> sync =
        ostrel.streamRequest(driftingUpload(), CallOptions.none());
    Drifting drifting = new Drifting();

    sync.send(drifting.message());

    assertEquals(1, drifting.serialisations.get());
    assertEquals(List.of(item(1, "drift-1")), script.written());
  }

  @Test
  void aFirstItemIsSerialisedExactlyOnceAndCarriedAsTheBytesThatSerialisationGave() {
    ScriptedConversation script = StreamingFixture.accepting(5, 100);
    fixture.willOpen(script);
    Drifting drifting = new Drifting();

    ostrel.streamRequest(driftingUpload(), CallOptions.none(), drifting.message());

    assertEquals(1, drifting.serialisations.get());
    assertEquals(
        ByteString.copyFromUtf8("drift-1"), fixture.rpcs.streamings().get(0).header().getPayload());
  }
}
