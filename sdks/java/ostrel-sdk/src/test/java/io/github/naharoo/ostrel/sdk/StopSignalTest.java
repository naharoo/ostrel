package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.Optional;
import org.junit.jupiter.api.Test;

class StopSignalTest {
  @Test
  void theFirstReasonIsTheOneKeptAndOnlyItsGiverIsToldSo() {
    StopSignal stop = new StopSignal();
    assertEquals(Optional.empty(), stop.why());
    assertTrue(stop.stopWith(new Cancelled.Gone()));
    assertFalse(stop.stopWith(new Cancelled.DrainTimeout()));
    assertEquals(Optional.of(new Cancelled.Gone()), stop.why());
  }
}
