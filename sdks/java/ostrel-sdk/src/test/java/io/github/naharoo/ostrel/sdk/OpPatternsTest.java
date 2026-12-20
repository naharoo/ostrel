package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import com.google.protobuf.StringValue;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

/**
 * The patterns an op can have, which of the client's entry points serves each, and that an op
 * handed to the wrong one is refused before anything is sent.
 */
class OpPatternsTest {
  private static final String ID = "t.Svc/Echo";
  private static final String REFUSED = "the sdk refused the request before sending it: ";

  private final StreamingFixture fixture = new StreamingFixture();
  private final Ostrel ostrel = new Ostrel(fixture.calls, () -> {});

  private static Op<StringValue, StringValue, Oops> unary() {
    return Op.unary(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private static Op<StringValue, StringValue, Oops> requestStream() {
    return Op.requestStream(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private static Op<StringValue, StringValue, Oops> streamRequest() {
    return Op.streamRequest(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private static Op<StringValue, StringValue, Oops> channel() {
    return Op.channel(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private static Op<StringValue, StringValue, Oops> broadcast() {
    return Op.broadcast(ID, "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode);
  }

  private void refused(String expected, Runnable entry) {
    CallException refused = assertThrows(CallException.class, entry::run);

    assertEquals(REFUSED + expected, refused.detail());
    assertEquals(OutcomeCode.REJECTED, refused.code());
    assertEquals(RejectReason.INVALID_ARGUMENT, refused.rejectReason());
    assertEquals(Executed.NO, refused.executed());
    assertEquals(Optional.empty(), refused.callId());
    assertEquals(List.of(), fixture.rpcs.streamings());
    assertEquals(List.of(), fixture.rpcs.invokes());
  }

  @Test
  void everyFactoryRefusesAnEmptyIdAnEmptyHashAndAnEmptyTypeNameAsTheUnaryOneDoes() {
    List<Runnable> emptyIds =
        List.of(
            () ->
                Op.requestStream(
                    "", "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode),
            () ->
                Op.streamRequest(
                    "", "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode),
            () ->
                Op.channel("", "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode),
            () ->
                Op.broadcast(
                    "", "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode));
    List<Runnable> emptyHashes =
        List.of(
            () ->
                Op.requestStream(
                    ID, "", "t", StringValue.parser(), StringValue.parser(), Oops::decode),
            () ->
                Op.streamRequest(
                    ID, "", "t", StringValue.parser(), StringValue.parser(), Oops::decode),
            () -> Op.channel(ID, "", "t", StringValue.parser(), StringValue.parser(), Oops::decode),
            () ->
                Op.broadcast(
                    ID, "", "t", StringValue.parser(), StringValue.parser(), Oops::decode));
    List<Runnable> emptyTypes =
        List.of(
            () ->
                Op.requestStream(
                    ID, "h", "", StringValue.parser(), StringValue.parser(), Oops::decode),
            () ->
                Op.streamRequest(
                    ID, "h", "", StringValue.parser(), StringValue.parser(), Oops::decode),
            () -> Op.channel(ID, "h", "", StringValue.parser(), StringValue.parser(), Oops::decode),
            () ->
                Op.broadcast(
                    ID, "h", "", StringValue.parser(), StringValue.parser(), Oops::decode));

    for (Runnable factory : emptyIds) {
      assertEquals(
          "an op id is empty",
          assertThrows(IllegalArgumentException.class, factory::run).getMessage());
    }
    for (Runnable factory : emptyHashes) {
      assertEquals(
          "a content hash is empty",
          assertThrows(IllegalArgumentException.class, factory::run).getMessage());
    }
    for (Runnable factory : emptyTypes) {
      assertEquals(
          "a request type name is empty",
          assertThrows(IllegalArgumentException.class, factory::run).getMessage());
    }
  }

  @Test
  void anOpOfTheOtherPatternIsRefusedByTheEntryPointOfEachStream() {
    refused(
        "`t.Svc/Echo` is a unary op, and `requestStream` serves request-stream ops",
        () -> ostrel.requestStream(unary(), StringValue.of("a"), CallOptions.none()));
    refused(
        "`t.Svc/Echo` is a broadcast op, and `requestStream` serves request-stream ops",
        () -> ostrel.requestStream(broadcast(), StringValue.of("a"), CallOptions.none()));
    refused(
        "`t.Svc/Echo` is a channel op, and `streamRequest` serves stream-request ops",
        () -> ostrel.streamRequest(channel(), CallOptions.none()));
    refused(
        "`t.Svc/Echo` is a channel op, and `streamRequest` serves stream-request ops",
        () -> ostrel.streamRequest(channel(), CallOptions.none(), StringValue.of("a")));
    refused(
        "`t.Svc/Echo` is a stream-request op, and `channel` serves channel ops",
        () -> ostrel.channel(streamRequest(), CallOptions.none()));
    refused(
        "`t.Svc/Echo` is a stream-request op, and `channel` serves channel ops",
        () -> ostrel.channel(streamRequest(), CallOptions.none(), StringValue.of("a")));
  }

  @Test
  void anOpThatIsNotABroadcastIsRefusedByTheEntryPointsOfOne() {
    refused(
        "`t.Svc/Echo` is a unary op, and `branches` serves broadcast ops",
        () -> ostrel.branches(unary(), StringValue.of("a"), CallOptions.none()));
    refused(
        "`t.Svc/Echo` is a request-stream op, and `collect` serves broadcast ops",
        () -> ostrel.collect(requestStream(), StringValue.of("a"), CallOptions.none()));
    refused(
        "`t.Svc/Echo` is a channel op, and `attachBroadcast` serves broadcast ops",
        () -> ostrel.attachBroadcast(channel(), CallId.parse(Frames.CALL)));
  }

  @Test
  void anOpThatIsNotOneResultIsRefusedByTheEntryPointsOfAResultCall() {
    refused(
        "`t.Svc/Echo` is a request-stream op, and `call` serves unary and broadcast ops",
        () -> ostrel.call(requestStream(), StringValue.of("a"), CallOptions.none()));
    refused(
        "`t.Svc/Echo` is a channel op, and `start` serves unary and broadcast ops",
        () -> ostrel.start(channel(), StringValue.of("a"), CallOptions.none()));
    refused(
        "`t.Svc/Echo` is a stream-request op, and `attach` serves unary and broadcast ops",
        () -> ostrel.attach(streamRequest(), CallId.parse(Frames.CALL)));
  }

  @Test
  void aStreamOpTakesTheOptionsAUnaryOneDoesAndRefusesTheSameOnes() {
    CallException refused =
        assertThrows(
            CallException.class,
            () ->
                ostrel.requestStream(
                    requestStream(),
                    StringValue.of("a"),
                    CallOptions.builder().targetGroup("east").build()));

    assertEquals(REFUSED + "`t.Svc/Echo` does not target a group", refused.detail());
    assertEquals(List.of(), fixture.rpcs.streamings());
  }
}
