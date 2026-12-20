package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.StringValue;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class HandlersTest {
  static final String HASH = "sha256:" + ContentHashTest.DIGEST;
  static final String OTHER_HASH = "sha256:" + "f".repeat(64);
  private static final byte[] DESCRIPTOR = {1, 2, 3};

  static Op<StringValue, StringValue, Oops> unary(String id) {
    return Op.unary(
        id,
        HASH,
        "google.protobuf.StringValue",
        StringValue.parser(),
        StringValue.parser(),
        Oops::decode);
  }

  static HandlerEntry echo(String id) {
    return HandlerEntry.unary(unary(id), (ctx, request) -> request);
  }

  private static HandlersException refused(Runnable build) {
    return assertThrows(HandlersException.class, build::run);
  }

  @Test
  void theOpsOfTheHandlersAreListedInOpIdOrderWhateverOrderTheyWereGivenIn() {
    Handlers handlers =
        Handlers.forContract(
            HASH,
            DESCRIPTOR,
            echo("a.v1.Svc2/M"),
            echo("a.v1.Svc/M"),
            echo("a.bc.v1.S/M"),
            echo("a.b.v1.S/M"),
            echo("a.v1.Svc/A"));
    assertEquals(
        List.of("a.b.v1.S/M", "a.bc.v1.S/M", "a.v1.Svc/A", "a.v1.Svc/M", "a.v1.Svc2/M"),
        handlers.ops().stream().map(OpId::toString).toList());
  }

  @Test
  void theHandlersKeepTheContractTheyServe() {
    Handlers handlers = Handlers.forContract(HASH, DESCRIPTOR, echo("a.v1.S/M"));
    assertEquals(ContentHash.parse(HASH), handlers.contentHash());
    assertArrayEquals(DESCRIPTOR, handlers.descriptorSet());
    Optional<HandlerEntry> entry = handlers.handler(OpId.parse("a.v1.S/M"));
    assertEquals(OpId.parse("a.v1.S/M"), entry.orElseThrow().op());
    assertEquals(Optional.empty(), handlers.handler(OpId.parse("a.v1.S/Other")));
  }

  @Test
  void aSetOfHandlersCannotBeChangedAfterItIsBuiltBytheArrayItWasBuiltFrom() {
    byte[] given = {1, 2, 3};
    Handlers handlers = Handlers.forContract(HASH, given, echo("a.v1.S/M"));
    given[0] = 9;
    assertArrayEquals(DESCRIPTOR, handlers.descriptorSet());
  }

  @Test
  void handlersAreRefusedWhenTheyAreNone() {
    HandlersException none = refused(() -> Handlers.forContract(HASH, DESCRIPTOR));
    assertEquals(HandlersException.Kind.NO_HANDLERS, none.kind());
    assertEquals("no handler is given to serve", none.getMessage());

    HandlersException twice =
        refused(() -> Handlers.forContract(HASH, DESCRIPTOR, echo("a.v1.S/M"), echo("a.v1.S/M")));
    assertEquals(HandlersException.Kind.OP_HANDLED_TWICE, twice.kind());
    assertEquals("the op `a.v1.S/M` has two handlers", twice.getMessage());

    HandlersException hash =
        refused(() -> Handlers.forContract("sha256:x", DESCRIPTOR, echo("a.v1.S/M")));
    assertEquals(HandlersException.Kind.CONTENT_HASH_UNREADABLE, hash.kind());
    assertEquals(
        "the content hash of the contract is unreadable: content hash digest may contain only"
            + " lowercase hex digits, found 'x' at character 0",
        hash.getMessage());
  }

  @Test
  void aHandlerOfAnOpWithNoOpIdIsRefusedWhereItIsMade() {
    HandlersException unreadable = refused(() -> echo("not-an-op"));
    assertEquals(HandlersException.Kind.OP_UNREADABLE, unreadable.kind());
    assertEquals(
        "`not-an-op` is no op id: OpId must separate the service from the method with `/`",
        unreadable.getMessage());
  }

  @Test
  void aHandlerOfAnotherPatternThanTheOpsIsRefusedWhereItIsMade() {
    Op<StringValue, StringValue, Oops> stream =
        Op.requestStream(
            "a.v1.S/Watch",
            HASH,
            "google.protobuf.StringValue",
            StringValue.parser(),
            StringValue.parser(),
            Oops::decode);
    HandlersException wrong = refused(() -> HandlerEntry.unary(stream, (ctx, request) -> request));
    assertEquals(HandlersException.Kind.WRONG_PATTERN, wrong.kind());
    assertEquals(
        "`a.v1.S/Watch` is a request-stream op, and `HandlerEntry.unary` serves unary and broadcast"
            + " ops",
        wrong.getMessage());
    Op<StringValue, StringValue, Oops> unary = unary("a.v1.S/M");
    assertEquals(
        "`a.v1.S/M` is a unary op, and `HandlerEntry.requestStream` serves request-stream ops",
        refused(() -> HandlerEntry.requestStream(unary, (ctx, request, out) -> {})).getMessage());
    assertEquals(
        "`a.v1.S/M` is a unary op, and `HandlerEntry.streamRequest` serves stream-request ops",
        refused(() -> HandlerEntry.streamRequest(unary, (ctx, items) -> StringValue.of("")))
            .getMessage());
    assertEquals(
        "`a.v1.S/M` is a unary op, and `HandlerEntry.channel` serves channel ops",
        refused(() -> HandlerEntry.channel(unary, (ctx, items, out) -> {})).getMessage());
  }

  @Test
  void aBroadcastOpIsServedByAUnaryHandler() {
    Op<StringValue, StringValue, Oops> broadcast =
        Op.broadcast(
            "a.v1.S/Notify",
            HASH,
            "google.protobuf.StringValue",
            StringValue.parser(),
            StringValue.parser(),
            Oops::decode);
    assertEquals(
        OpId.parse("a.v1.S/Notify"), HandlerEntry.unary(broadcast, (ctx, request) -> request).op());
  }

  @Test
  void everyKindOfHandlerKeepsItsOpAndItsPattern() {
    Op<StringValue, StringValue, Oops> watch =
        Op.requestStream(
            "a.v1.S/Watch",
            HASH,
            "google.protobuf.StringValue",
            StringValue.parser(),
            StringValue.parser(),
            Oops::decode);
    Op<StringValue, StringValue, Oops> sync =
        Op.streamRequest(
            "a.v1.S/Sync",
            HASH,
            "google.protobuf.StringValue",
            StringValue.parser(),
            StringValue.parser(),
            Oops::decode);
    Op<StringValue, StringValue, Oops> chat =
        Op.channel(
            "a.v1.S/Chat",
            HASH,
            "google.protobuf.StringValue",
            StringValue.parser(),
            StringValue.parser(),
            Oops::decode);
    assertEquals(Op.Pattern.UNARY, echo("a.v1.S/M").pattern());
    assertEquals(
        Op.Pattern.REQUEST_STREAM,
        HandlerEntry.requestStream(watch, (ctx, request, out) -> {}).pattern());
    assertEquals(
        Op.Pattern.STREAM_REQUEST,
        HandlerEntry.streamRequest(sync, (ctx, items) -> StringValue.of("")).pattern());
    assertEquals(Op.Pattern.CHANNEL, HandlerEntry.channel(chat, (ctx, items, out) -> {}).pattern());
  }

  @Test
  void aHandlerAndNothingAreNotAHandler() {
    assertEquals(
        "handler",
        assertThrows(NullPointerException.class, () -> HandlerEntry.unary(unary("a.v1.S/M"), null))
            .getMessage());
  }

  @Test
  void handlersOfTwoServicesOfOneContractAreServedTogether() {
    Handlers first = Handlers.forContract(HASH, DESCRIPTOR, echo("a.v1.S/B"));
    Handlers second = Handlers.forContract(HASH, DESCRIPTOR, echo("a.v1.T/A"), echo("a.v1.S/A"));
    Handlers both = first.and(second);
    assertEquals(
        List.of("a.v1.S/A", "a.v1.S/B", "a.v1.T/A"),
        both.ops().stream().map(OpId::toString).toList());
    assertEquals(1, first.ops().size());
    assertEquals(ContentHash.parse(HASH), both.contentHash());
  }

  @Test
  void handlersOfTwoContractsOrOfOneOpTwiceAreNotServedTogether() {
    Handlers first = Handlers.forContract(HASH, DESCRIPTOR, echo("a.v1.S/M"));
    Handlers other = Handlers.forContract(OTHER_HASH, DESCRIPTOR, echo("a.v1.T/M"));
    HandlersException different = refused(() -> first.and(other));
    assertEquals(HandlersException.Kind.DIFFERENT_CONTRACTS, different.kind());
    assertEquals(
        "the handlers belong to two contracts, `" + HASH + "` and `" + OTHER_HASH + "`",
        different.getMessage());

    HandlersException twice =
        refused(() -> first.and(Handlers.forContract(HASH, DESCRIPTOR, echo("a.v1.S/M"))));
    assertEquals(HandlersException.Kind.OP_HANDLED_TWICE, twice.kind());
    assertEquals("the op `a.v1.S/M` has two handlers", twice.getMessage());
    assertTrue(first.handler(OpId.parse("a.v1.S/M")).isPresent());
  }

  @Test
  void aRawHandlerServesAUnaryOpByItsIdAndAnIdThatIsNoOpIsRefused() {
    HandlerEntry entry = HandlerEntry.rawUnary("a.v1.S/M", (ctx, request) -> request);
    assertEquals("a.v1.S/M", entry.op().toString());
    assertEquals(Op.Pattern.UNARY, entry.pattern());
    HandlersException unreadable =
        assertThrows(
            HandlersException.class,
            () -> HandlerEntry.rawUnary("nothing", (ctx, request) -> request));
    assertEquals(HandlersException.Kind.OP_UNREADABLE, unreadable.kind());
    assertTrue(unreadable.getMessage().startsWith("`nothing` is no op id: "));
  }
}
