package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.ByteString;
import com.google.protobuf.CodedInputStream;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import java.io.IOException;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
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

  private static List<String> metadataNamesInWireOrder(CallHeader header) throws IOException {
    int metadataField = CallHeader.getDescriptor().findFieldByName("metadata").getNumber();
    CodedInputStream input = CodedInputStream.newInstance(header.toByteArray());
    List<String> names = new ArrayList<>();
    for (int tag = input.readTag(); tag != 0; tag = input.readTag()) {
      if (tag >>> 3 != metadataField) {
        input.skipField(tag);
        continue;
      }
      CodedInputStream entry = CodedInputStream.newInstance(input.readByteArray());
      for (int inner = entry.readTag(); inner != 0; inner = entry.readTag()) {
        if (inner >>> 3 == 1) {
          names.add(entry.readString());
        } else {
          entry.skipField(inner);
        }
      }
    }
    return names;
  }

  private static final List<String> NEITHER_SORTED_NOR_REVERSED =
      List.of("x-b", "x-a-b", "x-ab", "x-a", "x-c");
  private static final List<String> BY_WHOLE_NAME = List.of("x-a", "x-a-b", "x-ab", "x-b", "x-c");

  @Test
  void theMetadataOfAHeaderIsWrittenInTheOrderOfTheWholeNamesWhateverOrderItWasGivenIn()
      throws IOException {
    CallRequest request = CallRequest.of(OP, new byte[0]);
    for (String name : NEITHER_SORTED_NOR_REVERSED) {
      request.metadata(name, "v");
    }

    assertEquals(BY_WHOLE_NAME, metadataNamesInWireOrder(request.header()));
  }

  @Test
  void metadataAddedToACopyOfACallIsStillWrittenInTheOrderOfTheWholeNames() throws IOException {
    CallRequest request = CallRequest.of(OP, new byte[0]).metadata("x-b", "v");
    CallRequest copy = request.withTimeout(Duration.ofSeconds(1));
    for (String name : List.of("x-ab", "x-a", "x-c", "x-a-b")) {
      copy.metadata(name, "v");
    }

    assertEquals(BY_WHOLE_NAME, metadataNamesInWireOrder(copy.header()));
  }

  @Test
  void theMetadataOfTheOptionsOfACallIsWrittenInTheOrderOfTheWholeNames() throws IOException {
    CallOptions.Builder options = CallOptions.builder();
    for (String name : NEITHER_SORTED_NOR_REVERSED) {
      options.metadata(name, "v");
    }

    CallHeader header = CallRequest.of(OP, new byte[0], options.build()).header();

    assertEquals(BY_WHOLE_NAME, metadataNamesInWireOrder(header));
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
