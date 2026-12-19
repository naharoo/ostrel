package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.util.Optional;
import org.junit.jupiter.api.Test;

class OutcomeEnumsTest {
  @Test
  void everyWireOutcomeCodeHasTheNamedCodeHereAndTheUnspecifiedOneHasNone() {
    for (io.github.naharoo.ostrel.sdk.wire.OutcomeCode wire :
        io.github.naharoo.ostrel.sdk.wire.OutcomeCode.values()) {
      if (wire == io.github.naharoo.ostrel.sdk.wire.OutcomeCode.UNRECOGNIZED) {
        continue;
      }
      if (wire == io.github.naharoo.ostrel.sdk.wire.OutcomeCode.OUTCOME_CODE_UNSPECIFIED) {
        assertEquals(Optional.empty(), OutcomeCode.fromWire(wire.getNumber()), wire.name());
      } else {
        assertEquals(
            Optional.of(OutcomeCode.valueOf(wire.name())), OutcomeCode.fromWire(wire.getNumber()));
      }
    }
    assertEquals(16, OutcomeCode.values().length);
    assertEquals(Optional.empty(), OutcomeCode.fromWire(99));
  }

  @Test
  void anExecutionNumberNoValueHasIsReadUnspecified() {
    assertEquals(Executed.NO, Executed.fromWire(1));
    assertEquals(Executed.YES, Executed.fromWire(2));
    assertEquals(Executed.UNKNOWN, Executed.fromWire(3));
    assertEquals(Executed.UNSPECIFIED, Executed.fromWire(0));
    assertEquals(Executed.UNSPECIFIED, Executed.fromWire(77));
  }

  @Test
  void aRejectReasonNumberNoValueHasIsReadUnspecified() {
    RejectReason[] expected = {
      RejectReason.UNSPECIFIED,
      RejectReason.UNAUTHENTICATED,
      RejectReason.PERMISSION_DENIED,
      RejectReason.INVALID_ARGUMENT,
      RejectReason.NOT_FOUND,
      RejectReason.PAYLOAD_TOO_LARGE,
      RejectReason.UNSUPPORTED,
      RejectReason.POLICY_INVALID,
      RejectReason.INCOMPATIBLE_CONTRACT,
      RejectReason.SDK_UNSUPPORTED
    };
    for (int number = 0; number < expected.length; number++) {
      assertEquals(expected[number], RejectReason.fromWire(number), "number " + number);
    }
    assertEquals(RejectReason.UNSPECIFIED, RejectReason.fromWire(500));
  }

  @Test
  void aCallStateIsReadByNumberAndAnUnknownOneIsNone() {
    assertEquals(Optional.of(CallState.ADMITTED), CallState.fromWire(1));
    assertEquals(Optional.of(CallState.COMPLETED), CallState.fromWire(6));
    assertEquals(Optional.empty(), CallState.fromWire(0));
    assertEquals(Optional.empty(), CallState.fromWire(7));
  }
}
