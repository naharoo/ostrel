package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class ServeExceptionTest {
  @Test
  void aSessionTheNodeRefusedCarriesTheStatusAndTheNodesWordsBesideTheSentence() {
    ServeException error = ServeException.refused(RpcCode.PERMISSION_DENIED, "no such client");

    assertEquals(ServeException.Kind.REFUSED, error.kind());
    assertEquals(Optional.of("PERMISSION_DENIED"), error.code());
    assertEquals(Optional.of("no such client"), error.nodeMessage());
    assertEquals(
        "the node refused the session PERMISSION_DENIED: no such client", error.getMessage());
    assertEquals(Optional.empty(), error.contract());
    assertEquals(Optional.empty(), error.group());
  }

  @Test
  void theOneRegistrationTheNodeRefusedNamesItsContractAndGroupBesideTheSentence() {
    ServeException error =
        ServeException.oneRegistrationRefused(
            new Registrations.Refused("acme.orders.v1", GroupName.parse("billing")),
            RejectReason.INVALID_ARGUMENT,
            List.of("a", "b"));

    assertEquals(ServeException.Kind.ONE_REGISTRATION_REFUSED, error.kind());
    assertEquals(Optional.of("acme.orders.v1"), error.contract());
    assertEquals(Optional.of("billing"), error.group());
    assertEquals(
        "the node refused the registration of `acme.orders.v1` in the group `billing` "
            + RejectReason.INVALID_ARGUMENT
            + ": a, b",
        error.getMessage());
    assertEquals(Optional.empty(), error.code());
    assertEquals(Optional.empty(), error.nodeMessage());
  }

  @Test
  void everyOtherKindCarriesNoneOfTheFour() {
    ServeException stopped = ServeException.stoppedBeforeReady();

    assertEquals(Optional.empty(), stopped.code());
    assertEquals(Optional.empty(), stopped.nodeMessage());
    assertEquals(Optional.empty(), stopped.contract());
    assertEquals(Optional.empty(), stopped.group());
  }
}
