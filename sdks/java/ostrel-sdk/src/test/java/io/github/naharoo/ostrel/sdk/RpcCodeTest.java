package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.grpc.Status;
import java.util.EnumSet;
import java.util.Set;
import org.junit.jupiter.api.Test;

class RpcCodeTest {
  @Test
  void everyStatusOfTheTransportHasTheSameNamedCodeHere() {
    for (Status.Code code : Status.Code.values()) {
      assertEquals(code.name(), RpcCode.of(code).name());
    }
    assertEquals(Status.Code.values().length, RpcCode.values().length);
  }

  @Test
  void aCodeAnswersItsOwnName() {
    assertEquals("DEADLINE_EXCEEDED", RpcCode.DEADLINE_EXCEEDED.toString());
  }

  @Test
  void onlyTheStatusesALaterAttemptMayPassAreTransient() {
    Set<RpcCode> transients =
        EnumSet.of(
            RpcCode.CANCELLED,
            RpcCode.UNKNOWN,
            RpcCode.DEADLINE_EXCEEDED,
            RpcCode.RESOURCE_EXHAUSTED,
            RpcCode.ABORTED,
            RpcCode.INTERNAL,
            RpcCode.UNAVAILABLE);
    for (RpcCode code : RpcCode.values()) {
      assertEquals(transients.contains(code), code.isTransient(), code.name());
    }
    assertFalse(RpcCode.UNAUTHENTICATED.isTransient());
    assertTrue(RpcCode.UNAVAILABLE.isTransient());
  }
}
