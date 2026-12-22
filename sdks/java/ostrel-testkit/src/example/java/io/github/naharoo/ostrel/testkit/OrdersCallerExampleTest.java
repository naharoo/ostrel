package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import acme.orders.v1.OrdersOuterClass.CreateOrderRequest;
import io.acme.orders.AcmeOrdersV1Descriptor;
import io.acme.orders.Orders;
import io.github.naharoo.ostrel.sdk.CallException;
import io.github.naharoo.ostrel.sdk.CallId;
import io.github.naharoo.ostrel.sdk.Executed;
import io.github.naharoo.ostrel.sdk.Ostrel;
import io.github.naharoo.ostrel.sdk.OutcomeCode;
import io.github.naharoo.ostrel.sdk.RejectReason;
import java.util.Map;
import org.junit.jupiter.api.Test;

/**
 * The example tests of the kit: a caller of the generated {@code Orders.Client} against a real node
 * the kit starts from the image {@code OSTREL_IMAGE} names. Each test starts a node of its own and
 * stops it, whether it passed or not.
 */
class OrdersCallerExampleTest {
  private static final String PACKAGE = "acme.orders.v1";
  private static final CallId UNKNOWN_CALL = CallId.parse("c_0192e0a0-7b3c-7000-8000-000000000001");

  private static Contract orders() {
    return new Contract(PACKAGE, AcmeOrdersV1Descriptor.descriptorSet());
  }

  private static CreateOrderRequest request(String orderId) {
    return CreateOrderRequest.newBuilder().setOrderId(orderId).setSku("sku").setQuantity(1).build();
  }

  private static final String STREAM_ENDED_NOT_FOUND =
      "the call's stream broke before Ostrel accepted the call, which may have admitted it already: "
          + "the gateway ended the call's stream NOT_FOUND: unknown call";

  @Test
  void startsTheNodeFromTheImageItWasToldTo() {
    try (OstrelNode node = OstrelNode.start()) {
      NodeSource.Image image = assertInstanceOf(NodeSource.Image.class, node.source());
      assertEquals(System.getenv("OSTREL_IMAGE"), image.reference());
      assertNull(System.getenv("OSTREL_BIN"));
    }
  }

  @Test
  void takesTheContractOfAStubAndTakesItAgainUnchanged() {
    try (OstrelNode node = OstrelNode.start()) {
      node.push(orders());
      node.push(orders());
    }
  }

  @Test
  void refusesAContractThatIsNotADescriptorSetNamingThePackage() {
    try (OstrelNode node = OstrelNode.start()) {
      ContractRefused refused =
          assertThrows(
              ContractRefused.class, () -> node.push(new Contract(PACKAGE, new byte[] {1, 2, 3})));
      assertEquals(PACKAGE, refused.contract());
    }
  }

  @Test
  void endsACallToAnOpWhoseContractWasNeverPushedRejectedNotFoundNotExecuted() {
    try (OstrelNode node = OstrelNode.start();
        Ostrel client = node.connect()) {
      CallException failed =
          assertThrows(CallException.class, () -> new Orders.Client(client).create(request("o-1")));
      assertEquals(OutcomeCode.REJECTED, failed.code());
      assertEquals(RejectReason.NOT_FOUND, failed.rejectReason());
      assertEquals(Executed.NO, failed.executed());
      assertEquals("unknown op", failed.detail());
    }
  }

  @Test
  void endsACallToAPushedOpWithNoResponderNoRespondersNotExecuted() {
    try (OstrelNode node = OstrelNode.start();
        Ostrel client = node.connect()) {
      node.push(orders());
      CallException failed =
          assertThrows(CallException.class, () -> new Orders.Client(client).create(request("o-1")));
      assertEquals(OutcomeCode.NO_RESPONDERS, failed.code());
      assertEquals(Executed.NO, failed.executed());
    }
  }

  @Test
  void refusesARequestTheContractCannotKeyBeforeItIsSent() {
    try (OstrelNode node = OstrelNode.start();
        Ostrel client = node.connect()) {
      node.push(orders());
      CallException failed =
          assertThrows(CallException.class, () -> new Orders.Client(client).create(request("")));
      assertEquals(OutcomeCode.REJECTED, failed.code());
      assertEquals(RejectReason.INVALID_ARGUMENT, failed.rejectReason());
      assertEquals(Executed.NO, failed.executed());
      assertEquals(
          "the sdk refused the request before sending it: the idempotency key field `order_id` "
              + "of `acme.orders.v1.Orders/Create` is empty",
          failed.detail());
    }
  }

  @Test
  void answersUnavailableWithUnknownCallToTheStatusOfACallTheNodeNeverSaw() {
    try (OstrelNode node = OstrelNode.start();
        Ostrel client = node.connect()) {
      CallException failed = assertThrows(CallException.class, () -> client.status(UNKNOWN_CALL));
      assertEquals(OutcomeCode.UNAVAILABLE, failed.code());
      assertEquals(STREAM_ENDED_NOT_FOUND, failed.detail());
      assertEquals(STREAM_ENDED_NOT_FOUND, failed.detail());
    }
  }

  @Test
  void answersUnavailableWithUnknownCallToTheCancelOfACallTheNodeNeverSaw() {
    try (OstrelNode node = OstrelNode.start();
        Ostrel client = node.connect()) {
      CallException failed =
          assertThrows(CallException.class, () -> client.cancel(UNKNOWN_CALL, "no longer needed"));
      assertEquals(OutcomeCode.UNAVAILABLE, failed.code());
      assertEquals(STREAM_ENDED_NOT_FOUND, failed.detail());
    }
  }

  @Test
  void letsInAClientThatNamesItsIdWithAnySecret() {
    try (OstrelNode node = OstrelNode.start();
        Ostrel client = node.connect("billing-worker")) {
      CallException failed = assertThrows(CallException.class, () -> client.status(UNKNOWN_CALL));
      assertEquals(OutcomeCode.UNAVAILABLE, failed.code());
      assertEquals(STREAM_ENDED_NOT_FOUND, failed.detail());
    }
  }

  @Test
  void failsNamingTheImageWhenTheImageDoesNotExistAndStartsNoNodeFromAnotherSource() {
    String missing = "ostrel:no-such-image-" + ProcessHandle.current().pid();
    NodeStartError failed =
        assertThrows(NodeStartError.class, () -> OstrelNode.start(Map.of("OSTREL_IMAGE", missing)));
    assertTrue(failed.getMessage().contains("OSTREL_IMAGE=" + missing), failed.getMessage());
    assertTrue(failed.getMessage().contains(missing), failed.getMessage());
  }

  @Test
  void doesNotFallBackToTheImageWhenTheBinaryItNamesIsNotThere() {
    String missing = "ostrel:no-such-image-" + ProcessHandle.current().pid();
    NodeStartError failed =
        assertThrows(
            NodeStartError.class,
            () ->
                OstrelNode.start(
                    Map.of("OSTREL_BIN", "/nonexistent/ostrel", "OSTREL_IMAGE", missing)));
    assertTrue(failed.getMessage().contains("OSTREL_BIN=/nonexistent/ostrel"), failed.getMessage());
    assertTrue(!failed.getMessage().contains(missing), failed.getMessage());
  }

  @Test
  void refusesAnImageThatIsSetAndEmptyRatherThanChoosingAnother() {
    NodeSourceError refused =
        assertThrows(NodeSourceError.class, () -> OstrelNode.start(Map.of("OSTREL_IMAGE", "")));
    assertEquals(
        "`OSTREL_IMAGE` is set and empty; unset it or name what it takes", refused.getMessage());
  }
}
