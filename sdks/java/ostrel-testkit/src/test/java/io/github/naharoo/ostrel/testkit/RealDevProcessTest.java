package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;

import java.time.Duration;
import java.util.List;
import org.junit.jupiter.api.Test;

class RealDevProcessTest {
  private static final Duration BOUND = Duration.ofSeconds(30);

  @Test
  void aRealProcessGivesItsLinesAndThenTheEndOfItsOutput() throws Exception {
    DevProcess process =
        ProcessSpawner.real().spawn(List.of("sh", "-c", "echo out; echo err 1>&2"));

    assertEquals(new DevProcess.LineOutcome.Line("out"), process.nextLine(BOUND));
    assertEquals(new DevProcess.LineOutcome.Line("err"), process.nextLine(BOUND));
    assertInstanceOf(DevProcess.LineOutcome.Ended.class, process.nextLine(BOUND));
    assertInstanceOf(DevProcess.LineOutcome.Ended.class, process.nextLine(BOUND));
    assertEquals(new DevProcess.ExitOutcome.Exited(0), process.waitFor(BOUND));
  }

  @Test
  void aRealProcessCanBeTerminatedAndThenKilled() throws Exception {
    DevProcess process = ProcessSpawner.real().spawn(List.of("sh", "-c", "echo up; sleep 600"));

    assertEquals(new DevProcess.LineOutcome.Line("up"), process.nextLine(BOUND));
    process.terminate();
    DevProcess.ExitOutcome exit = process.waitFor(BOUND);
    if (exit instanceof DevProcess.ExitOutcome.TimedOut) {
      process.kill();
      process.waitFor(BOUND);
    }
    assertInstanceOf(DevProcess.ExitOutcome.Exited.class, process.waitFor(BOUND));
  }
}
