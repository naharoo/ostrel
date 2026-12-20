package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import com.google.protobuf.InvalidProtocolBufferException;
import com.google.protobuf.StringValue;
import io.github.naharoo.ostrel.sdk.Registrations.Declared;
import io.github.naharoo.ostrel.sdk.wire.ExchangePattern;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame.FrameCase;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class EngineStreamTest extends CallingTest {
  private static final String WATCH = "a.v1.Feed/Watch";
  private static final String SYNC = "a.v1.Feed/Sync";
  private static final String CHAT = "a.v1.Feed/Chat";
  private static final String UNARY_CALL = "c_01950000-0000-7000-8000-000000000002";

  private static ByteString message(String text) {
    return StringValue.of(text).toByteString();
  }

  private static String text(ByteString payload) {
    try {
      return StringValue.parseFrom(payload).getValue();
    } catch (InvalidProtocolBufferException unreadable) {
      throw new AssertionError("a payload that is no string", unreadable);
    }
  }

  private HandlerEntry watch() {
    return HandlerEntry.requestStream(
        Op.requestStream(
            WATCH,
            HandlersTest.HASH,
            "google.protobuf.StringValue",
            StringValue.parser(),
            StringValue.parser(),
            Oops::decode),
        (ctx, request, out) -> {
          behaviours.enter();
          behaviours.say("started:" + request.getValue());
          for (String each : request.getValue().split(",", -1)) {
            out.send(StringValue.of(each));
          }
        });
  }

  private HandlerEntry sync() {
    return HandlerEntry.streamRequest(
        Op.streamRequest(
            SYNC,
            HandlersTest.HASH,
            "google.protobuf.StringValue",
            StringValue.parser(),
            StringValue.parser(),
            Oops::decode),
        (ctx, items) -> {
          behaviours.enter();
          behaviours.say("started");
          StringBuilder joined = new StringBuilder();
          try {
            while (items.hasNext()) {
              joined.append(joined.length() == 0 ? "" : ",").append(items.next().getValue());
            }
          } catch (IncomingException stopped) {
            behaviours.say("incoming_stopped:" + stopped.cancelled().orElseThrow().describe());
            throw ctx.cancelledError();
          }
          return StringValue.of(joined.toString());
        });
  }

  private HandlerEntry chat() {
    return HandlerEntry.channel(
        Op.channel(
            CHAT,
            HandlersTest.HASH,
            "google.protobuf.StringValue",
            StringValue.parser(),
            StringValue.parser(),
            Oops::decode),
        (ctx, items, out) -> {
          behaviours.enter();
          behaviours.say("started");
          out.send(StringValue.of("hi"));
          while (items.hasNext()) {
            behaviours.say("read:" + items.next().getValue());
          }
        });
  }

  private EngineFixture streaming() {
    Handlers handlers =
        Handlers.forContract(
            HandlersTest.HASH, new byte[] {1, 2, 3}, behaviours.entry(OP), watch(), sync(), chat());
    return behaviours.observed(
        new EngineFixture(
            Registrations.of(List.of(new Declared(RegistrationTest.draft("g1", 2), handlers))),
            Duration.ofSeconds(30)));
  }

  private static List<SessionClientFrame> frames(EngineFixture fixture, FrameCase kind) {
    return fixture.sent().stream().filter(frame -> frame.getFrameCase() == kind).toList();
  }

  @Test
  void aRequestStreamHandlerSendsItsItemsFromOneAgainstItsCreditsAndAnswersWithAnEmptyResult() {
    EngineFixture fixture = streaming();
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            Invoking.stream(CALL, 1, WATCH, ExchangePattern.REQUEST_STREAM, message("a,b,c"), 2)));
    assertEquals("started:a,b,c", behaviours.report());
    fixture.link.awaitSent(4);
    List<SessionClientFrame> items = frames(fixture, FrameCase.ITEM);
    assertEquals(2, items.size());
    assertEquals(1, items.get(0).getItem().getSeq());
    assertEquals("a", text(items.get(0).getItem().getPayload()));
    assertEquals(2, items.get(1).getItem().getSeq());
    assertEquals("b", text(items.get(1).getItem().getPayload()));
    assertEquals(List.of(), results(fixture), "the result waits for the items");
    fixture.serverSends(Invoking.credits(CALL, 1, 1, 10));
    fixture.link.awaitSent(6);
    assertEquals(
        List.of(
            FrameCase.REGISTER,
            FrameCase.GRANT,
            FrameCase.ITEM,
            FrameCase.ITEM,
            FrameCase.ITEM,
            FrameCase.RESULT),
        fixture.sentKinds());
    assertEquals(3, frames(fixture, FrameCase.ITEM).get(2).getItem().getSeq());
    assertEquals(ByteString.EMPTY, results(fixture).get(0).getPayload());
    end(fixture, ended);
  }

  @Test
  void aStreamRequestHandlerGrantsCreditBackForEachItemItTakesAndAnswersWhenTheCallerHalfCloses() {
    EngineFixture fixture = streaming();
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            Invoking.stream(CALL, 1, SYNC, ExchangePattern.STREAM_REQUEST, ByteString.EMPTY, 2)));
    assertEquals("started", behaviours.report());
    fixture.serverSends(Invoking.item(CALL, 1, 1, message("a")));
    fixture.link.awaitSent(3);
    SessionClientFrame first = fixture.sent().get(2);
    assertEquals(FrameCase.STREAM_CREDITS, first.getFrameCase());
    assertEquals(1, first.getStreamCredits().getItems());
    assertEquals(message("a").size(), first.getStreamCredits().getBytes());
    fixture.serverSends(Invoking.item(CALL, 1, 2, message("bb")));
    fixture.link.awaitSent(4);
    assertEquals(message("bb").size(), fixture.sent().get(3).getStreamCredits().getBytes());
    assertEquals(List.of(), results(fixture));
    fixture.serverSends(Invoking.halfClose(CALL, 1, 3));
    fixture.link.awaitSent(5);
    assertEquals("a,bb", text(results(fixture).get(0).getPayload()));
    end(fixture, ended);
  }

  @Test
  void theFirstItemAStreamRequestCarriesInItsInvocationIsItemOne() {
    EngineFixture fixture = streaming();
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            Invoking.stream(CALL, 1, SYNC, ExchangePattern.STREAM_REQUEST, message("x"), 2)));
    assertEquals("started", behaviours.report());
    fixture.serverSends(Invoking.item(CALL, 1, 2, message("y")));
    fixture.serverSends(Invoking.halfClose(CALL, 1, 3));
    fixture.link.awaitSent(5);
    assertEquals(
        List.of(
            FrameCase.REGISTER,
            FrameCase.GRANT,
            FrameCase.STREAM_CREDITS,
            FrameCase.STREAM_CREDITS,
            FrameCase.RESULT),
        fixture.sentKinds());
    assertEquals("x,y", text(results(fixture).get(0).getPayload()));
    end(fixture, ended);
  }

  @Test
  void aChannelHandlerWritesItsOwnItemsAndEndsWhenTheCallerHalfCloses() {
    EngineFixture fixture = streaming();
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            Invoking.stream(CALL, 1, CHAT, ExchangePattern.CHANNEL, ByteString.EMPTY, 2)));
    assertEquals("started", behaviours.report());
    fixture.link.awaitSent(3);
    assertEquals(FrameCase.ITEM, fixture.sent().get(2).getFrameCase());
    assertEquals(1, fixture.sent().get(2).getItem().getSeq());
    assertEquals("hi", text(fixture.sent().get(2).getItem().getPayload()));
    fixture.serverSends(Invoking.item(CALL, 1, 1, message("one")));
    assertEquals("read:one", behaviours.report());
    fixture.serverSends(Invoking.halfClose(CALL, 1, 2));
    fixture.link.awaitSent(5);
    assertEquals(
        List.of(
            FrameCase.REGISTER,
            FrameCase.GRANT,
            FrameCase.ITEM,
            FrameCase.STREAM_CREDITS,
            FrameCase.RESULT),
        fixture.sentKinds());
    end(fixture, ended);
  }

  @Test
  void
      aStreamTheNodeEndsStopsTheHandlerWithTheOutcomeAndTheAttemptEndsWithACancelAcknowledgement() {
    EngineFixture fixture = streaming();
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(
        Invoking.frame(
            Invoking.stream(CALL, 1, SYNC, ExchangePattern.STREAM_REQUEST, ByteString.EMPTY, 2)));
    assertEquals("started", behaviours.report());
    fixture.serverSends(Invoking.streamEnd(CALL, 1, "IDLE"));
    assertEquals(
        "incoming_stopped:the node ended the stream: STREAM_INTERRUPTED (IDLE)",
        behaviours.report());
    fixture.link.awaitSent(3);
    assertEquals(
        io.github.naharoo.ostrel.sdk.wire.Result.ResultCase.CANCELLED,
        results(fixture).get(0).getResultCase());
    end(fixture, ended);
  }

  @Test
  void aStreamingHandlerIsStoppedAndForgottenWhenTheSessionIsLostAndAUnaryOneIsKept() {
    EngineFixture fixture = streaming();
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(UNARY_CALL, 1, "gate:g")));
    assertEquals("started:gate:g", behaviours.report());
    fixture.serverSends(
        Invoking.frame(
            Invoking.stream(CALL, 1, SYNC, ExchangePattern.STREAM_REQUEST, ByteString.EMPTY, 2)));
    assertEquals("started", behaviours.report());
    fixture.link.serverEnds(GONE);
    assertEquals(
        "incoming_stopped:the session that carried the stream was lost", behaviours.report());
    Background.await(ended);
    assertEquals(List.of(new AttemptKey(UNARY_CALL, "", 1)), fixture.attempts.inFlight());
    assertEquals(List.of(), results(fixture), "nothing is written for the stream");
    behaviours.release("g");
  }

  @Test
  void aFrameOfAStreamForAnAttemptWithNoStreamIsIgnoredAndTheSessionGoesOn() {
    EngineFixture fixture = streaming();
    CompletableFuture<Ended> ended = session(fixture);
    fixture.serverSends(Invoking.frame(invoke(CALL, 1, "gate:g")));
    assertEquals("started:gate:g", behaviours.report());
    int before = fixture.sent().size();
    fixture.serverSends(Invoking.item(CALL, 1, 1, message("a")));
    fixture.serverSends(Invoking.credits(CALL, 1, 1, 1));
    fixture.serverSends(Invoking.halfClose(CALL, 1, 2));
    fixture.serverSends(Invoking.item(UNARY_CALL, 9, 1, message("a")));
    assertEquals(before, fixture.sent().size());
    assertFalse(ended.isDone());
    behaviours.release("g");
    fixture.link.awaitSent(before + 1);
    assertEquals("released:g", results(fixture).get(0).getPayload().toStringUtf8());
    assertTrue(behaviours.quiet());
    end(fixture, ended);
  }
}
