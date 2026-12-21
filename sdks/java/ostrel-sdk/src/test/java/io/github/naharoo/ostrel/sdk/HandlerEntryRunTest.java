package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import com.google.protobuf.StringValue;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.NoSuchElementException;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class HandlerEntryRunTest {
  private static final Ctx CTX = Ctxs.unary();

  private static ByteString text(String value) {
    return StringValue.of(value).toByteString();
  }

  private static Op<StringValue, StringValue, Oops> op(String pattern) {
    return switch (pattern) {
      case "unary" -> HandlersTest.unary("a.v1.S/M");
      case "requestStream" ->
          Op.requestStream(
              "a.v1.S/M",
              HandlersTest.HASH,
              "google.protobuf.StringValue",
              StringValue.parser(),
              StringValue.parser(),
              Oops::decode);
      case "streamRequest" ->
          Op.streamRequest(
              "a.v1.S/M",
              HandlersTest.HASH,
              "google.protobuf.StringValue",
              StringValue.parser(),
              StringValue.parser(),
              Oops::decode);
      default ->
          Op.channel(
              "a.v1.S/M",
              HandlersTest.HASH,
              "google.protobuf.StringValue",
              StringValue.parser(),
              StringValue.parser(),
              Oops::decode);
    };
  }

  private static final class Source implements ItemSource {
    private final List<Object> script;
    boolean closed;

    Source(Object... script) {
      this.script = new ArrayList<>(List.of(script));
    }

    @Override
    public Optional<ByteString> next() {
      if (script.isEmpty()) {
        return Optional.empty();
      }
      Object step = script.remove(0);
      if (step instanceof IncomingException failed) {
        throw failed;
      }
      return Optional.of((ByteString) step);
    }

    @Override
    public void close() {
      closed = true;
    }
  }

  @Test
  void aUnaryHandlerIsGivenTheDecodedRequestAndItsResponseIsEncoded() {
    HandlerEntry entry =
        HandlerEntry.unary(op("unary"), (ctx, request) -> StringValue.of(request.getValue() + "!"));
    Handled handled = entry.run(CTX, text("hi"), new Source(), item -> {});
    assertEquals(new Handled.Response(text("hi!")), handled);
  }

  @Test
  void aRequestThatDoesNotDecodeIsAnErrorTheOpDoesNotDeclareAndTheHandlerIsNotRun() {
    boolean[] ran = {false};
    HandlerEntry entry =
        HandlerEntry.unary(
            op("unary"),
            (ctx, request) -> {
              ran[0] = true;
              return request;
            });
    Handled handled =
        entry.run(
            CTX, ByteString.copyFrom(new byte[] {(byte) 0xff, 0x01}), new Source(), item -> {});
    Handled.Undeclared undeclared = assertInstanceOf(Handled.Undeclared.class, handled);
    assertTrue(undeclared.description().startsWith("the request does not decode: "));
    assertEquals(false, ran[0]);
  }

  @Test
  void whatAHandlerThrowsIsDeclaredUndeclaredOrCancelledAndAnythingElseIsLeftForTheRuntime() {
    HandlerEntry declared =
        HandlerEntry.unary(
            op("unary"),
            (ctx, request) -> {
              throw HandlerException.declared(new Oops("no")).retryable().withMessage("busy");
            });
    assertEquals(
        new Handled.Declared("test.Oops", StringValue.of("no").toByteString(), true, "busy"),
        declared.run(CTX, text("x"), new Source(), item -> {}));
    HandlerEntry undeclared =
        HandlerEntry.unary(
            op("unary"),
            (ctx, request) -> {
              throw HandlerException.undeclared("the secret");
            });
    assertEquals(
        new Handled.Undeclared("the secret"),
        undeclared.run(CTX, text("x"), new Source(), item -> {}));
    HandlerEntry cancelled =
        HandlerEntry.unary(
            op("unary"),
            (ctx, request) -> {
              throw ctx.cancelledError();
            });
    assertEquals(new Handled.Stopped(), cancelled.run(CTX, text("x"), new Source(), item -> {}));
    HandlerEntry panicking =
        HandlerEntry.unary(
            op("unary"),
            (ctx, request) -> {
              throw new IllegalStateException("boom");
            });
    IllegalStateException panic =
        assertThrows(
            IllegalStateException.class,
            () -> panicking.run(CTX, text("x"), new Source(), item -> {}));
    assertEquals("boom", panic.getMessage());
  }

  @Test
  void aRawUnaryHandlerReadsAndAnswersTheBytes() {
    HandlerEntry entry =
        HandlerEntry.rawUnary(
            "a.v1.S/M",
            (ctx, request) ->
                (new String(request, StandardCharsets.UTF_8) + "?")
                    .getBytes(StandardCharsets.UTF_8));
    assertEquals(
        new Handled.Response(ByteString.copyFromUtf8("a?")),
        entry.run(CTX, ByteString.copyFromUtf8("a"), new Source(), item -> {}));
  }

  @Test
  void aRawStreamingHandlerWorksOnTheBytesOfTheItemsAndAnswersTheBytes() {
    List<ByteString> sent = new ArrayList<>();
    for (Op.Pattern pattern :
        List.of(Op.Pattern.REQUEST_STREAM, Op.Pattern.STREAM_REQUEST, Op.Pattern.CHANNEL)) {
      HandlerEntry entry =
          HandlerEntry.rawStreaming(
              "a.v1.S/M",
              pattern,
              (ctx, request, incoming, outgoing) -> {
                outgoing.send(ByteString.copyFromUtf8("out"));
                return (request.toStringUtf8() + incoming.next().orElseThrow().toStringUtf8())
                    .getBytes(StandardCharsets.UTF_8);
              });
      assertEquals(OpId.parse("a.v1.S/M"), entry.op());
      assertEquals(pattern, entry.pattern());
      assertEquals(
          new Handled.Response(ByteString.copyFromUtf8("rq-item")),
          entry.run(
              CTX,
              ByteString.copyFromUtf8("rq"),
              new Source(ByteString.copyFromUtf8("-item")),
              sent::add));
    }
    assertEquals(3, sent.size());
  }

  @Test
  void aRawStreamingHandlerThatThrowsTheCancelledErrorEndsAsStopped() {
    HandlerEntry entry =
        HandlerEntry.rawStreaming(
            "a.v1.S/M",
            Op.Pattern.CHANNEL,
            (ctx, request, incoming, outgoing) -> {
              throw HandlerException.cancelled();
            });
    assertEquals(new Handled.Stopped(), entry.run(CTX, ByteString.EMPTY, new Source(), item -> {}));
  }

  @Test
  void aRawStreamingHandlerIsRefusedForAPatternThatIsNotStreamingAndForAnUnreadableId() {
    HandlersException unary =
        assertThrows(
            HandlersException.class,
            () ->
                HandlerEntry.rawStreaming(
                    "a.v1.S/M",
                    Op.Pattern.UNARY,
                    (ctx, request, incoming, outgoing) -> request.toByteArray()));
    assertEquals(HandlersException.Kind.WRONG_PATTERN, unary.kind());
    HandlersException unreadable =
        assertThrows(
            HandlersException.class,
            () ->
                HandlerEntry.rawStreaming(
                    "no id",
                    Op.Pattern.CHANNEL,
                    (ctx, request, incoming, outgoing) -> request.toByteArray()));
    assertEquals(HandlersException.Kind.OP_UNREADABLE, unreadable.kind());
  }

  @Test
  void aRequestStreamHandlerSendsItsItemsThroughTheSinkAndAnswersAnEmptyResponse() {
    List<ByteString> sent = new ArrayList<>();
    HandlerEntry entry =
        HandlerEntry.requestStream(
            op("requestStream"),
            (ctx, request, out) -> {
              out.send(StringValue.of(request.getValue() + "1"));
              out.send(StringValue.of(request.getValue() + "2"));
            });
    Handled handled = entry.run(CTX, text("a"), new Source(), sent::add);
    assertEquals(new Handled.Response(ByteString.EMPTY), handled);
    assertEquals(List.of(text("a1"), text("a2")), sent);
  }

  @Test
  void aStreamRequestHandlerReadsDecodedItemsAndAnswersWithTheResponse() {
    HandlerEntry entry =
        HandlerEntry.streamRequest(
            op("streamRequest"),
            (ctx, items) -> {
              StringBuilder joined = new StringBuilder();
              while (items.hasNext()) {
                joined.append(items.next().getValue());
              }
              return StringValue.of(joined.toString());
            });
    Handled handled =
        entry.run(CTX, ByteString.EMPTY, new Source(text("a"), text("b")), item -> {});
    assertEquals(new Handled.Response(text("ab")), handled);
  }

  @Test
  void aChannelHandlerReadsAndSendsAndAnswersAnEmptyResponse() {
    List<ByteString> sent = new ArrayList<>();
    HandlerEntry entry =
        HandlerEntry.channel(
            op("channel"),
            (ctx, items, out) -> {
              out.send(StringValue.of("hi"));
              while (items.hasNext()) {
                out.send(items.next());
              }
            });
    Handled handled = entry.run(CTX, ByteString.EMPTY, new Source(text("a")), sent::add);
    assertEquals(new Handled.Response(ByteString.EMPTY), handled);
    assertEquals(List.of(text("hi"), text("a")), sent);
  }

  @Test
  void anIncomingEndsCleanlyReadsAnItemThatDoesNotDecodeAndGoesOnAndFailsOnceWhenTheStreamFails() {
    Source source =
        new Source(
            text("a"),
            ByteString.copyFrom(new byte[] {(byte) 0xff, 0x01}),
            text("b"),
            IncomingException.outOfOrder(4, 9));
    Incoming<StringValue> incoming = Items.incoming(source, op("streamRequest"));
    assertTrue(incoming.hasNext());
    assertTrue(incoming.hasNext(), "asking twice does not take the item");
    assertEquals("a", incoming.next().getValue());
    assertTrue(incoming.hasNext());
    IncomingException undecodable = assertThrows(IncomingException.class, incoming::next);
    assertEquals(IncomingException.Kind.UNDECODABLE, undecodable.kind());
    assertTrue(undecodable.getMessage().startsWith("an item of the caller does not decode: "));
    assertEquals("b", incoming.next().getValue());
    IncomingException failed = assertThrows(IncomingException.class, incoming::hasNext);
    assertEquals(IncomingException.Kind.OUT_OF_ORDER, failed.kind());
    assertEquals("the caller's item 9 came where item 4 was due", failed.getMessage());
    assertEquals(false, incoming.hasNext(), "after the failure the stream has ended");
    assertThrows(NoSuchElementException.class, incoming::next);
    incoming.close();
    assertTrue(source.closed);
  }

  @Test
  void theOtherReasonsAReadFailsSayWhatHappened() {
    assertEquals(
        "the caller sent an item after it half-closed",
        IncomingException.afterHalfClose().getMessage());
    assertEquals(
        IncomingException.Kind.AFTER_HALF_CLOSE, IncomingException.afterHalfClose().kind());
    IncomingException stopped = IncomingException.stopped(new Cancelled.Gone());
    assertEquals(IncomingException.Kind.STOPPED, stopped.kind());
    assertEquals(Optional.of(new Cancelled.Gone()), stopped.cancelled());
    assertEquals("the attempt has ended on the node", stopped.getMessage());
    assertEquals(Optional.empty(), IncomingException.afterHalfClose().cancelled());
  }

  @Test
  void theReasonsASendFailsSayWhatHappened() {
    SendException stopped = SendException.stopped(new Cancelled.DrainTimeout());
    assertEquals(SendException.Kind.STOPPED, stopped.kind());
    assertEquals(Optional.of(new Cancelled.DrainTimeout()), stopped.cancelled());
    assertEquals("the responder's drain timeout passed", stopped.getMessage());
    SendException large = SendException.itemTooLarge(12, 10);
    assertEquals(SendException.Kind.ITEM_TOO_LARGE, large.kind());
    assertEquals("an item of 12 bytes is over the 10 the op allows", large.getMessage());
    SendException many = SendException.tooManyItems(3);
    assertEquals(SendException.Kind.TOO_MANY_ITEMS, many.kind());
    assertEquals("the op allows 3 items and all were sent", many.getMessage());
    assertEquals(Optional.empty(), many.cancelled());
  }
}
