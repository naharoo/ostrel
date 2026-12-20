package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import org.junit.jupiter.api.Test;

class SilenceBoundTest {
  @Test
  void aStreamIsBrokenForSilenceOnlyAfterTheWindowOfResubmissionIsOver() {
    Duration silence =
        AcceptedCall.DEFAULT_KEEPALIVE_INTERVAL.multipliedBy(CallStream.MISSED_KEEPALIVES);

    assertTrue(
        silence.compareTo(Calls.WINDOW) > 0,
        "a silence of "
            + silence
            + " must outlast the window of resubmission of "
            + Calls.WINDOW
            + ", or a Silent break before acceptance could be resubmitted");
  }
}
