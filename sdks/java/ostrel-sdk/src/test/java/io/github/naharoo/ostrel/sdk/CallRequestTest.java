package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import java.time.Duration;
import java.util.Optional;
import java.util.regex.Pattern;
import org.junit.jupiter.api.Test;

class CallRequestTest {
  private static final String OP = "acme.orders.v1.Orders/Create";
  private static final Pattern UUID_V7 =
      Pattern.compile("[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}");

  @Test
  void aCallLeavesEveryOptionItWasNotGivenEmptySoThatTheOpPolicyDecides() {
    CallHeader header = CallRequest.of(OP, new byte[] {1, 2}).header();

    assertEquals(OP, header.getOp());
    assertEquals(ByteString.copyFrom(new byte[] {1, 2}), header.getPayload());
    assertTrue(header.hasPayload());
    assertEquals("", header.getOnBehalfOf());
    assertEquals("", header.getIdempotencyKey());
    assertFalse(header.hasTimeout());
    assertEquals("", header.getTargetGroup());
    assertEquals(0, header.getMetadataCount());
    assertEquals("", header.getDescriptorHash());
    assertEquals("", header.getTypeName());
    assertEquals(0, header.getMaxAttempts());
  }

  @Test
  void everyOptionTheCallerSetsReachesTheHeader() {
    CallHeader header =
        CallRequest.of(OP, new byte[0])
            .requestType("acme.orders.v1.CreateOrderRequest")
            .compiledFrom("sha256:abc")
            .onBehalfOf("user.jwt")
            .timeout(Duration.ofMillis(2_500))
            .targetGroup("eu")
            .metadata("x-tenant", "acme")
            .idempotencyKey("k-1")
            .header();

    assertEquals("acme.orders.v1.CreateOrderRequest", header.getTypeName());
    assertEquals("sha256:abc", header.getDescriptorHash());
    assertEquals("user.jwt", header.getOnBehalfOf());
    assertEquals(Frames.duration(Duration.ofMillis(2_500)), header.getTimeout());
    assertEquals("eu", header.getTargetGroup());
    assertEquals("acme", header.getMetadataOrThrow("x-tenant"));
    assertEquals("k-1", header.getIdempotencyKey());
  }

  @Test
  void aCallHasAClientRequestIdOfItsOwnThatEveryCopyOfItKeeps() {
    CallRequest call = CallRequest.of(OP, new byte[0]);

    assertTrue(UUID_V7.matcher(call.header().getClientRequestId()).matches());
    assertNotEquals(
        call.header().getClientRequestId(),
        CallRequest.of(OP, new byte[0]).header().getClientRequestId());
    assertEquals(
        call.header().getClientRequestId(),
        call.withTimeout(Duration.ofSeconds(1)).header().getClientRequestId());
  }

  @Test
  void aCopyWithATighterTimeoutChangesNothingElse() {
    CallRequest call =
        CallRequest.of(OP, new byte[] {9}).keyedByRequest().timeout(Duration.ofSeconds(30));

    CallRequest tighter = call.withTimeout(Duration.ofSeconds(26));

    assertEquals(Optional.of(Duration.ofSeconds(30)), call.timeoutLimit());
    assertEquals(Optional.of(Duration.ofSeconds(26)), tighter.timeoutLimit());
    assertTrue(tighter.isKeyed());
    assertArrayEquals(
        call.header().getPayload().toByteArray(), tighter.header().getPayload().toByteArray());
  }

  @Test
  void onlyACallTheNodeCanRecogniseASecondSubmissionOfIsKeyed() {
    assertFalse(CallRequest.of(OP, new byte[0]).isKeyed());
    assertFalse(CallRequest.of(OP, new byte[0]).idempotencyKey("k").isKeyed());
    assertTrue(CallRequest.of(OP, new byte[0]).keyedByRequest().isKeyed());
    assertFalse(CallRequest.of(OP, new byte[0]).deduplicatingOnItsHeaderKey().isKeyed());
    assertFalse(
        CallRequest.of(OP, new byte[0]).deduplicatingOnItsHeaderKey().idempotencyKey("").isKeyed());
    assertTrue(
        CallRequest.of(OP, new byte[0])
            .deduplicatingOnItsHeaderKey()
            .idempotencyKey("k")
            .isKeyed());
  }

  @Test
  void aKeyNamedEmptyIsTold() {
    assertTrue(CallRequest.of(OP, new byte[0]).idempotencyKey("").namesAnEmptyKey());
    assertFalse(CallRequest.of(OP, new byte[0]).namesAnEmptyKey());
    assertFalse(CallRequest.of(OP, new byte[0]).idempotencyKey("k").namesAnEmptyKey());
  }

  @Test
  void aMissingKeyIsGeneratedOnceAsARandomUuidAndKeptByEveryCopyAndNamedOneIsKept() {
    CallRequest generated = CallRequest.of(OP, new byte[0]).generatingAMissingKey();

    String key = generated.header().getIdempotencyKey();
    assertTrue(
        Pattern.matches("[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", key),
        key);
    assertEquals(key, generated.header().getIdempotencyKey());
    assertEquals(key, generated.withTimeout(Duration.ofSeconds(1)).header().getIdempotencyKey());
    assertTrue(generated.isKeyed());
    assertEquals(
        "mine",
        CallRequest.of(OP, new byte[0])
            .idempotencyKey("mine")
            .generatingAMissingKey()
            .header()
            .getIdempotencyKey());
  }

  @Test
  void aTimeoutLimitIsNothingWhenNoneWasGiven() {
    assertEquals(Optional.empty(), CallRequest.of(OP, new byte[0]).timeoutLimit());
  }
}
