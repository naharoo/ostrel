package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.AttemptRef;
import java.util.ArrayList;
import java.util.List;
import org.junit.jupiter.api.Test;

class AttemptKeyTest {
  static final String CALL_A = "c_01950000-0000-7000-8000-00000000000a";
  static final String CALL_B = "c_01950000-0000-7000-8000-00000000000b";

  private static AttemptRef ref(String call, String branch, int attempt) {
    return AttemptRef.newBuilder().setCallId(call).setBranch(branch).setAttempt(attempt).build();
  }

  @Test
  void anAttemptIsReadFromWhatAFrameNamesAndWrittenBack() {
    AttemptRef named = ref(CALL_A, "g1", 2);
    AttemptKey key = AttemptKey.parse(named);
    assertEquals(new AttemptKey(CALL_A, "g1", 2), key);
    assertEquals(named, key.toWire());
    assertEquals("", AttemptKey.parse(ref(CALL_A, "", 1)).branch());
  }

  @Test
  void whatNamesNoAttemptIsRefusedWithTheTextItNamedItBy() {
    assertEquals(
        "c_x/g1/1",
        assertThrows(IllegalArgumentException.class, () -> AttemptKey.parse(ref("c_x", "g1", 1)))
            .getMessage());
    assertEquals(
        CALL_A + "/G/1",
        assertThrows(IllegalArgumentException.class, () -> AttemptKey.parse(ref(CALL_A, "G", 1)))
            .getMessage());
    assertEquals(
        CALL_A + "//0",
        assertThrows(IllegalArgumentException.class, () -> AttemptKey.parse(ref(CALL_A, "", 0)))
            .getMessage());
  }

  @Test
  void attemptsOrderByTheCallThenTheBranchThenTheNumber() {
    List<AttemptKey> keys =
        new ArrayList<>(
            List.of(
                new AttemptKey(CALL_B, "", 1),
                new AttemptKey(CALL_A, "g2", 1),
                new AttemptKey(CALL_A, "", 10),
                new AttemptKey(CALL_A, "g1", 2),
                new AttemptKey(CALL_A, "", 9)));
    keys.sort(null);
    assertEquals(
        List.of(
            new AttemptKey(CALL_A, "", 9),
            new AttemptKey(CALL_A, "", 10),
            new AttemptKey(CALL_A, "g1", 2),
            new AttemptKey(CALL_A, "g2", 1),
            new AttemptKey(CALL_B, "", 1)),
        keys);
    assertTrue(new AttemptKey(CALL_A, "", 1).compareTo(new AttemptKey(CALL_A, "", 1)) == 0);
  }

  @Test
  void anAttemptNumberIsAnUnsignedNumberSoTheLargestOrdersLast() {
    AttemptKey largest = AttemptKey.parse(ref(CALL_A, "", -1));
    assertTrue(largest.compareTo(new AttemptKey(CALL_A, "", 10)) > 0);
    assertEquals(ref(CALL_A, "", -1), largest.toWire());
  }
}
