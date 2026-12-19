package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import com.google.protobuf.StringValue;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import java.time.Duration;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class OpTest {
  private static final String ID = "t.Svc/Echo";

  private static Op<StringValue, StringValue, Oops> echo() {
    return Op.unary(
        ID,
        "sha256:h",
        "google.protobuf.StringValue",
        StringValue.parser(),
        StringValue.parser(),
        Oops::decode);
  }

  private static StringValue request(String text) {
    return StringValue.of(text);
  }

  private static CallException refused(Op<StringValue, StringValue, Oops> op, CallOptions options) {
    return assertThrows(CallException.class, () -> op.prepare(request("x"), options));
  }

  private static void assertInvalid(CallException refused, String detail) {
    assertEquals(OutcomeCode.REJECTED, refused.code());
    assertEquals(RejectReason.INVALID_ARGUMENT, refused.rejectReason());
    assertEquals(Executed.NO, refused.executed());
    assertEquals(
        Optional.of(new Interruption.InvalidRequest(detail)), refused.failure().interruption());
  }

  @Test
  void aCallCarriesTheOpTheTypeTheHashAndTheRequestOnTheWire() {
    CallHeader header = echo().prepare(request("hi"), CallOptions.none()).header();

    assertEquals(ID, header.getOp());
    assertEquals("google.protobuf.StringValue", header.getTypeName());
    assertEquals("sha256:h", header.getDescriptorHash());
    assertEquals(ByteString.copyFrom(request("hi").toByteArray()), header.getPayload());
    assertEquals("", header.getIdempotencyKey());
  }

  @Test
  void theOptionsOfACallReachItsHeader() {
    Op<StringValue, StringValue, Oops> op = echo().targetsGroup().keyedByHeader();

    CallHeader header =
        op.prepare(
                request("hi"),
                CallOptions.builder()
                    .timeout(Duration.ofSeconds(3))
                    .onBehalfOf("jwt")
                    .targetGroup("eu")
                    .idempotencyKey("k")
                    .metadata("x-a", "1")
                    .build())
            .header();

    assertEquals(Frames.duration(Duration.ofSeconds(3)), header.getTimeout());
    assertEquals("jwt", header.getOnBehalfOf());
    assertEquals("eu", header.getTargetGroup());
    assertEquals("k", header.getIdempotencyKey());
    assertEquals("1", header.getMetadataOrThrow("x-a"));
  }

  @Test
  void aTargetGroupIsRefusedOnAnOpThatDoesNotTargetOne() {
    CallException refused = refused(echo(), CallOptions.builder().targetGroup("eu").build());

    assertInvalid(refused, "`" + ID + "` does not target a group");
  }

  @Test
  void aKeyInTheHeaderIsRefusedOnAnOpThatDoesNotTakeOneThere() {
    String detail = "`" + ID + "` does not take an idempotency key in the call's header";
    CallOptions key = CallOptions.builder().idempotencyKey("k").build();

    assertInvalid(refused(echo(), key), detail);
    assertInvalid(refused(echo().atLeastOnce(), key), detail);
  }

  @Test
  void aKeyInTheHeaderIsRefusedOnAnOpWhoseKeyIsInItsRequestBecauseTheNodeIgnoresIt() {
    String detail = "`" + ID + "` does not take an idempotency key in the call's header";
    Op<StringValue, StringValue, Oops> op =
        echo().atLeastOnce().keyedByRequest().keyField("value", r -> r.getValue().isEmpty());

    assertInvalid(refused(op, CallOptions.builder().idempotencyKey("k").build()), detail);
  }

  @Test
  void aKeyNamedEmptyIsRefusedWhereOneIsTaken() {
    CallException refused =
        refused(echo().keyedByHeader(), CallOptions.builder().idempotencyKey("").build());

    assertInvalid(refused, "the idempotency key of `" + ID + "` is empty");
  }

  @Test
  void aKeyNamedEmptyIsRefusedAsKeyNotTakenWhereNoneIs() {
    assertInvalid(
        refused(echo(), CallOptions.builder().idempotencyKey("").build()),
        "`" + ID + "` does not take an idempotency key in the call's header");
  }

  @Test
  void anOpThatTakesAKeyInTheHeaderAcceptsOneOrNone() {
    Op<StringValue, StringValue, Oops> op = echo().atLeastOnce().keyedByHeader();

    assertEquals(
        "k",
        op.prepare(request("x"), CallOptions.builder().idempotencyKey("k").build())
            .header()
            .getIdempotencyKey());
    assertEquals("", op.prepare(request("x"), CallOptions.none()).header().getIdempotencyKey());
  }

  @Test
  void anOpThatGeneratesAMissingKeyGivesEveryCallOneAndKeepsTheOneNamed() {
    Op<StringValue, StringValue, Oops> op = echo().atLeastOnce().generatingMissingKey();

    String first = op.prepare(request("x"), CallOptions.none()).header().getIdempotencyKey();
    String second = op.prepare(request("x"), CallOptions.none()).header().getIdempotencyKey();

    assertFalse(first.isEmpty());
    assertTrue(!first.equals(second));
    assertEquals(
        "mine",
        op.prepare(request("x"), CallOptions.builder().idempotencyKey("mine").build())
            .header()
            .getIdempotencyKey());
  }

  @Test
  void aKeyFieldThatIsEmptyIsRefusedBeforeAnythingIsSentWhateverTheDelivery() {
    for (Op<StringValue, StringValue, Oops> op :
        java.util.List.of(
            echo().keyField("value", r -> r.getValue().isEmpty()),
            echo().atLeastOnce().keyedByRequest().keyField("value", r -> r.getValue().isEmpty()))) {
      CallException refused =
          assertThrows(CallException.class, () -> op.prepare(request(""), CallOptions.none()));

      assertInvalid(refused, "the idempotency key field `value` of `" + ID + "` is empty");
      op.prepare(request("set"), CallOptions.none());
    }
  }

  @Test
  void aCallTheNodeCanRecogniseASecondSubmissionOfIsMarkedKeyedOnlyForAnAtLeastOnceOp() {
    StringValue set = request("set");

    assertTrue(
        echo()
            .atLeastOnce()
            .keyedByRequest()
            .keyField("value", r -> false)
            .prepare(set, CallOptions.none())
            .isKeyed());
    assertFalse(echo().keyedByRequest().prepare(set, CallOptions.none()).isKeyed());
    assertFalse(echo().keyField("value", r -> false).prepare(set, CallOptions.none()).isKeyed());
    assertTrue(
        echo().atLeastOnce().generatingMissingKey().prepare(set, CallOptions.none()).isKeyed());
    assertTrue(
        echo()
            .atLeastOnce()
            .keyedByHeader()
            .prepare(set, CallOptions.builder().idempotencyKey("k").build())
            .isKeyed());
    assertFalse(echo().atLeastOnce().keyedByHeader().prepare(set, CallOptions.none()).isKeyed());
    assertFalse(
        echo()
            .keyedByHeader()
            .prepare(set, CallOptions.builder().idempotencyKey("k").build())
            .isKeyed());
  }

  @Test
  void aDeprecatedOpSaysSo() {
    assertTrue(echo().deprecated().isDeprecated());
    assertFalse(echo().isDeprecated());
  }

  @Test
  void anOpNeedsAnIdAHashAndATypeName() {
    assertEquals(
        "an op id is empty",
        assertThrows(
                IllegalArgumentException.class,
                () ->
                    Op.unary(
                        "", "h", "t", StringValue.parser(), StringValue.parser(), Oops::decode))
            .getMessage());
    assertEquals(
        "a content hash is empty",
        assertThrows(
                IllegalArgumentException.class,
                () ->
                    Op.unary(ID, "", "t", StringValue.parser(), StringValue.parser(), Oops::decode))
            .getMessage());
    assertEquals(
        "a request type name is empty",
        assertThrows(
                IllegalArgumentException.class,
                () ->
                    Op.unary(ID, "h", "", StringValue.parser(), StringValue.parser(), Oops::decode))
            .getMessage());
    assertInstanceOf(Op.class, echo());
  }
}
