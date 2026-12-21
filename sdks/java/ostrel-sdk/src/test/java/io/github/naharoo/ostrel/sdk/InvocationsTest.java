package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.AttributeValue;
import io.github.naharoo.ostrel.sdk.wire.ExchangePattern;
import io.github.naharoo.ostrel.sdk.wire.Identity;
import io.github.naharoo.ostrel.sdk.wire.Invocation;
import io.github.naharoo.ostrel.sdk.wire.StreamLimits;
import io.github.naharoo.ostrel.sdk.wire.StringList;
import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import java.time.Duration;
import java.time.Instant;
import java.util.List;
import java.util.Optional;
import java.util.SortedMap;
import java.util.TreeMap;
import org.junit.jupiter.api.Test;

class InvocationsTest {
  private static Invoked read(Invocation.Builder invocation) {
    Served served = Invocations.read(invocation.build());
    return assertInstanceOf(Served.Invocation.class, served).invoked();
  }

  private static UnreadableInvocation unreadable(Invocation.Builder invocation) {
    return assertInstanceOf(Served.Unreadable.class, Invocations.read(invocation.build()))
        .invocation();
  }

  @Test
  void anInvocationIsReadIntoEveryPartOfTheCallTheHandlerIsTold() {
    Invoked invoked =
        read(
            Invoking.unary(2, "hello")
                .setIdempotencyKey("k-9")
                .setTenant("acme")
                .setRequestType("acme.orders.v1.CreateOrderRequest")
                .setResponseType("acme.orders.v1.CreateOrderResponse")
                .addDeclaredErrors("OutOfStock")
                .setForwardedToken("fwd-token")
                .putMetadata("x-ostrel-meta-region", "eu")
                .setClient(Identity.newBuilder().setId("billing").putLabels("zone", "eu"))
                .setUser(Identity.newBuilder().setId("ana")));
    CallDetails details = invoked.details();
    assertEquals(RegistrationsTest.ONE, invoked.regId());
    assertEquals("acme.orders.v1.Orders/Create", invoked.op().toString());
    assertEquals(ByteString.copyFromUtf8("hello"), invoked.payload());
    assertEquals(Optional.of(Duration.ofSeconds(30)), invoked.timeLeft());
    assertEquals(Optional.empty(), invoked.stream());
    assertEquals(new AttemptKey(Invoking.CALL, "", 2), details.attempt());
    assertEquals(invoked.op(), details.op());
    assertEquals(Invoking.DEADLINE, details.deadline());
    assertEquals(Optional.empty(), details.attemptDeadline());
    assertEquals(List.of("OutOfStock"), details.declaredErrors());
    assertEquals("acme.orders.v1.CreateOrderRequest", details.requestType());
    assertEquals("acme.orders.v1.CreateOrderResponse", details.responseType());
    assertEquals(Optional.of("k-9"), details.idempotencyKey());
    assertEquals("eu", details.metadata().get("x-ostrel-meta-region"));
    assertEquals("billing", details.client().id());
    assertEquals("eu", details.client().labels().get("zone"));
    assertEquals("ana", details.user().orElseThrow().id());
    assertEquals("acme", details.tenant());
    assertEquals("fwd-token", details.forwardedToken().orElseThrow().expose());
  }

  @Test
  void anEmptyKeyTokenAndUserAreNoneAndAnUnstatedTimeLeftIsNone() {
    Invoked invoked =
        read(Invoking.unary(1, "x").clearTimeLeft().clearUser().setIdempotencyKey(""));
    assertEquals(Optional.empty(), invoked.timeLeft());
    assertEquals(Optional.empty(), invoked.details().idempotencyKey());
    assertEquals(Optional.empty(), invoked.details().forwardedToken());
    assertEquals(Optional.empty(), invoked.details().user());
    Invoked blankUser = read(Invoking.unary(1, "x").setUser(Identity.newBuilder().setId("")));
    assertEquals(Optional.empty(), blankUser.details().user());
  }

  @Test
  void theDeadlineOfTheCtxIsTheSoonerOfTheCallsAndTheAttemptsWhichIsKept() {
    Instant sooner = Invoking.DEADLINE.minusSeconds(10);
    Invoked attemptFirst =
        read(Invoking.unary(1, "x").setAttemptDeadline(Frames.timestamp(sooner)));
    assertEquals(sooner, attemptFirst.details().deadline());
    assertEquals(Optional.of(sooner), attemptFirst.details().attemptDeadline());
    Instant later = Invoking.DEADLINE.plusSeconds(10);
    Invoked callFirst = read(Invoking.unary(1, "x").setAttemptDeadline(Frames.timestamp(later)));
    assertEquals(Invoking.DEADLINE, callFirst.details().deadline());
    assertEquals(Optional.of(later), callFirst.details().attemptDeadline());
  }

  @Test
  void aAttributeOfEachTypeIsKeptExactlyIncludingA64BitIntegerAFloatCouldNotHold() {
    Identity.Builder user =
        Identity.newBuilder()
            .setId("ana")
            .putAttributes("limit", AttributeValue.newBuilder().setIntValue(Long.MAX_VALUE).build())
            .putAttributes(
                "above_float", AttributeValue.newBuilder().setIntValue(9007199254740993L).build())
            .putAttributes(
                "lowest", AttributeValue.newBuilder().setIntValue(Long.MIN_VALUE).build())
            .putAttributes("active", AttributeValue.newBuilder().setBoolValue(true).build())
            .putAttributes("name", AttributeValue.newBuilder().setStringValue("Ana").build())
            .putAttributes(
                "tags",
                AttributeValue.newBuilder()
                    .setStringListValue(StringList.newBuilder().addValues("a").addValues("b"))
                    .build());
    Attributes attributes =
        read(Invoking.unary(1, "x").setUser(user))
            .details()
            .user()
            .orElseThrow()
            .attributes()
            .orElseThrow();
    assertEquals(Optional.of(Long.MAX_VALUE), attributes.get("limit").orElseThrow().asInt());
    assertEquals(
        Optional.of(9007199254740993L), attributes.get("above_float").orElseThrow().asInt());
    assertEquals(Optional.of(Long.MIN_VALUE), attributes.get("lowest").orElseThrow().asInt());
    assertEquals(Optional.of(true), attributes.get("active").orElseThrow().asBool());
    assertEquals(Optional.of("Ana"), attributes.get("name").orElseThrow().asText());
    assertEquals(Optional.of(List.of("a", "b")), attributes.get("tags").orElseThrow().asTextList());
    assertEquals(Optional.empty(), attributes.get("name").orElseThrow().asInt());
    assertEquals(Optional.empty(), attributes.get("limit").orElseThrow().asText());
    assertEquals(Optional.empty(), attributes.get("tags").orElseThrow().asBool());
    assertEquals(Optional.empty(), attributes.get("active").orElseThrow().asTextList());
    assertEquals(
        List.of("above_float", "active", "limit", "lowest", "name", "tags"),
        List.copyOf(attributes.asMap().keySet()));
    assertEquals(6, attributes.size());
    assertFalse(attributes.isEmpty());
    assertEquals(Optional.empty(), attributes.get("none"));
  }

  @Test
  void anIdentityThatCarriesNoAttributesHasNone() {
    Invoked invoked = read(Invoking.unary(1, "x"));
    assertEquals(Optional.empty(), invoked.details().client().attributes());
    Identity withEmptyValue =
        Identity.newBuilder()
            .setId("ana")
            .putAttributes("blank", AttributeValue.getDefaultInstance())
            .build();
    Attributes none =
        read(Invoking.unary(1, "x").setUser(withEmptyValue))
            .details()
            .user()
            .orElseThrow()
            .attributes()
            .orElseThrow();
    assertTrue(none.isEmpty(), "a value with no kind is left out");
  }

  @Test
  void aTraceparentOfVersion00IsTheTraceTheHandlerRunsInAndItsBaggageIsDecoded() {
    HandlerTrace trace =
        read(Invoking.unary(1, "x")
                .setTrace(
                    TraceContext.newBuilder()
                        .setTraceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
                        .setBaggage(
                            "tier=gold, user = ana%20maria;prop=1,k=%zz,k2=%4,bad key=1,=x,novalue,m=%C3%A9")))
            .details()
            .trace();
    assertEquals(Optional.of("4bf92f3577b34da6a3ce929d0e0e4736"), trace.traceId());
    SortedMap<String, String> expected = new TreeMap<>();
    expected.put("tier", "gold");
    expected.put("user", "ana maria");
    expected.put("m", "\u00e9");
    assertEquals(expected, trace.baggage());
  }

  @Test
  void aTraceparentThatIsNotOfVersion00InLowerCaseHexOfTheExactLengthsAndNotAllZeroIsNoTrace() {
    for (String bad :
        List.of(
            "",
            "ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e473-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-1",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-0g",
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra")) {
      HandlerTrace trace =
          read(Invoking.unary(1, "x").setTrace(TraceContext.newBuilder().setTraceparent(bad)))
              .details()
              .trace();
      assertEquals(Optional.empty(), trace.traceId(), bad);
    }
    assertEquals(Optional.empty(), read(Invoking.unary(1, "x")).details().trace().traceId());
    assertTrue(read(Invoking.unary(1, "x")).details().trace().baggage().isEmpty());
  }

  @Test
  void theChannelsOfAStreamingInvocationAndTheLimitsOfItsItemsAreRead() {
    Invoked watch =
        read(
            Invoking.unary(1, "a,b")
                .setExchangePattern(ExchangePattern.REQUEST_STREAM)
                .setInitialCredits(4)
                .setInitialCreditBytes(100)
                .setStream(StreamLimits.newBuilder().setMaxItemBytes(10).setMaxItems(3)));
    assertEquals(
        new StreamStart(StreamKind.REQUEST_STREAM, false, 4, 100, 10, 3),
        watch.stream().orElseThrow());
    Invoked sync =
        read(
            Invoking.unary(1, "first")
                .setExchangePattern(ExchangePattern.STREAM_REQUEST)
                .setInitialCredits(2));
    assertEquals(
        new StreamStart(StreamKind.STREAM_REQUEST, true, 2, 0, -1L, 0),
        sync.stream().orElseThrow());
    Invoked chat =
        read(
            Invoking.unary(1, "x")
                .clearPayload()
                .setExchangePattern(ExchangePattern.CHANNEL)
                .setStream(StreamLimits.newBuilder().setMaxItemBytes(7)));
    assertEquals(
        new StreamStart(StreamKind.CHANNEL, false, 0, 0, 7, 0), chat.stream().orElseThrow());
    assertTrue(StreamKind.CHANNEL.hasUp() && StreamKind.CHANNEL.hasDown());
    assertTrue(StreamKind.REQUEST_STREAM.hasDown() && !StreamKind.REQUEST_STREAM.hasUp());
    assertTrue(StreamKind.STREAM_REQUEST.hasUp() && !StreamKind.STREAM_REQUEST.hasDown());
  }

  @Test
  void anInvocationThatCannotBeReadSaysWhatIsWrongAndKeepsWhatCouldBeRead() {
    UnreadableInvocation noAttempt = unreadable(Invoking.unary(1, "x").clearRef());
    assertEquals(UnreadableInvocation.Fault.NO_ATTEMPT, noAttempt.fault());
    assertEquals("the invocation names no attempt", noAttempt.message());
    assertEquals(Optional.empty(), noAttempt.attempt());
    assertEquals(Optional.of(RegistrationsTest.ONE), noAttempt.regId());

    UnreadableInvocation badAttempt =
        unreadable(
            Invoking.unary(1, "x")
                .setRef(
                    io.github.naharoo.ostrel.sdk.wire.AttemptRef.newBuilder()
                        .setCallId("nope")
                        .setAttempt(1)));
    assertEquals(UnreadableInvocation.Fault.ATTEMPT_UNREADABLE, badAttempt.fault());
    assertEquals("the invocation names `nope//1`, which is no attempt", badAttempt.message());
    assertEquals(Optional.empty(), badAttempt.attempt());

    UnreadableInvocation badOp = unreadable(Invoking.unary(1, "x").setOp("not an op"));
    assertEquals(UnreadableInvocation.Fault.OP_UNREADABLE, badOp.fault());
    assertEquals("the invocation names `not an op`, which is no op", badOp.message());
    assertEquals(Optional.of(new AttemptKey(Invoking.CALL, "", 1)), badOp.attempt());

    UnreadableInvocation badRegistration = unreadable(Invoking.unary(1, "x").setRegId("reg"));
    assertEquals(UnreadableInvocation.Fault.REGISTRATION_UNREADABLE, badRegistration.fault());
    assertEquals("the invocation names `reg`, which is no registration", badRegistration.message());
    assertEquals(Optional.empty(), badRegistration.regId());

    UnreadableInvocation noDeadline = unreadable(Invoking.unary(1, "x").clearDeadline());
    assertEquals(UnreadableInvocation.Fault.NO_DEADLINE, noDeadline.fault());
    assertEquals("the invocation names no deadline", noDeadline.message());

    com.google.protobuf.Timestamp far =
        com.google.protobuf.Timestamp.newBuilder().setSeconds(Long.MAX_VALUE).build();
    for (Invocation.Builder bad :
        List.of(
            Invoking.unary(1, "x").setDeadline(far),
            Invoking.unary(1, "x").setAttemptDeadline(far))) {
      UnreadableInvocation notATime = unreadable(bad);
      assertEquals(UnreadableInvocation.Fault.DEADLINE_NOT_A_TIME, notATime.fault());
      assertEquals("a deadline of the invocation is no time", notATime.message());
    }

    UnreadableInvocation negative =
        unreadable(Invoking.unary(1, "x").setTimeLeft(Frames.duration(Duration.ofSeconds(-1))));
    assertEquals(UnreadableInvocation.Fault.TIME_LEFT_NEGATIVE, negative.fault());
    assertEquals("the time the invocation says is left is negative", negative.message());

    UnreadableInvocation noClient = unreadable(Invoking.unary(1, "x").clearClient());
    assertEquals(UnreadableInvocation.Fault.NO_CLIENT, noClient.fault());
    assertEquals("the invocation names no client", noClient.message());

    for (int number : new int[] {0, 99, -1, Integer.MAX_VALUE, Integer.MIN_VALUE}) {
      UnreadableInvocation noPattern =
          unreadable(Invoking.unary(1, "x").setExchangePatternValue(number));
      assertEquals(
          UnreadableInvocation.Fault.EXCHANGE_PATTERN_UNREADABLE, noPattern.fault(), "" + number);
      assertEquals("the invocation names no exchange pattern this sdk knows", noPattern.message());
    }

    UnreadableInvocation noRequest =
        unreadable(
            Invoking.unary(1, "x")
                .clearPayload()
                .setExchangePattern(ExchangePattern.REQUEST_STREAM));
    assertEquals(UnreadableInvocation.Fault.NO_REQUEST, noRequest.fault());
    assertEquals("the invocation of a request-stream carries no request", noRequest.message());
  }
}
