package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.Iterator;
import java.util.List;
import org.junit.jupiter.api.Test;

class BinaryStarterTest {
  private static final NodeSource.Binary BINARY =
      new NodeSource.Binary("/opt/ostrel", "OSTREL_BIN=/opt/ostrel");

  private static String bound(String port, String address, String listener) {
    return "{\"msg\":\"this node bound a port\",\"port\":\""
        + port
        + "\",\"address\":\""
        + address
        + "\""
        + (listener == null ? "" : ",\"listener\":\"" + listener + "\"")
        + "}";
  }

  private static final String READY = "{\"msg\":\"this node is ready\"}";

  private static final List<String> STARTED =
      List.of(
          "OSTREL DEV MODE. THIS NODE IS NOT SECURE",
          bound("ops", "127.0.0.1:9001", null),
          bound("control", "127.0.0.1:39487", null),
          bound("listener", "127.0.0.1:35559", "dev"),
          "{\"msg\":\"not a bound port\"}",
          READY);

  private static final class ManualClock implements PollClock {
    long now;

    @Override
    public long nanoTime() {
      return now;
    }

    @Override
    public void pause() {
      throw new AssertionError("the starter waits on the process, never on a pause");
    }
  }

  private static final class FakeDevProcess implements DevProcess {
    private final ManualClock clock = new ManualClock();
    private final Iterator<String> lines;
    private final boolean held;
    private final int exitCode;
    private final Duration pace;
    private boolean terminated;
    private boolean killed;

    FakeDevProcess(List<String> lines, boolean held, int exitCode) {
      this(lines, held, exitCode, Duration.ZERO);
    }

    /**
     * A process that takes {@code pace} of the clock to say each line, as a real one takes time.
     */
    FakeDevProcess(List<String> lines, boolean held, int exitCode, Duration pace) {
      this.lines = lines.iterator();
      this.held = held;
      this.exitCode = exitCode;
      this.pace = pace;
    }

    @Override
    public LineOutcome nextLine(Duration timeout) {
      if (lines.hasNext()) {
        clock.now += pace.toNanos();
        return new LineOutcome.Line(lines.next());
      }
      if (held) {
        clock.now += timeout.toNanos();
        return new LineOutcome.TimedOut();
      }
      return new LineOutcome.Ended();
    }

    @Override
    public void terminate() {
      terminated = true;
    }

    @Override
    public void kill() {
      killed = true;
    }

    @Override
    public ExitOutcome waitFor(Duration timeout) {
      return new ExitOutcome.Exited(exitCode);
    }
  }

  private static final class FakeProcessSpawner implements ProcessSpawner {
    private List<String> argv = List.of();
    private String config = "";
    private final FakeDevProcess process;
    private final IOException refusal;

    FakeProcessSpawner(FakeDevProcess process) {
      this(process, null);
    }

    FakeProcessSpawner(FakeDevProcess process, IOException refusal) {
      this.process = process;
      this.refusal = refusal;
    }

    @Override
    public DevProcess spawn(List<String> argv) throws IOException {
      this.argv = argv;
      this.config = Files.readString(Path.of(argv.get(argv.indexOf("--config") + 1)));
      if (refusal != null) {
        throw refusal;
      }
      return process;
    }
  }

  private static BinaryStarter starter(FakeProcessSpawner spawn) {
    return new BinaryStarter(
        spawn, Duration.ofMillis(400), Duration.ofSeconds(5), spawn.process.clock);
  }

  @Test
  void aNodeThatSaysItIsReadyHasThePortsItSaidItBound() {
    FakeProcessSpawner spawn = new FakeProcessSpawner(new FakeDevProcess(STARTED, false, 0));

    RunningNode running = starter(spawn).start(BINARY);

    assertEquals(new Endpoints("127.0.0.1", 35559, 39487), running.endpoints());
  }

  @Test
  void theBinaryRunsDevOnPortZeroWithAConfigItWrote() {
    FakeProcessSpawner spawn = new FakeProcessSpawner(new FakeDevProcess(STARTED, false, 0));

    starter(spawn).start(BINARY);

    assertEquals(List.of("/opt/ostrel", "dev"), spawn.argv.subList(0, 2));
    assertEquals("127.0.0.1:0", spawn.argv.get(spawn.argv.indexOf("--data-bind") + 1));
    assertEquals("127.0.0.1:0", spawn.argv.get(spawn.argv.indexOf("--control-bind") + 1));
    assertEquals("json", spawn.argv.get(spawn.argv.indexOf("--log-format") + 1));
    assertEquals(DevNodeProtocol.binaryConfig(), spawn.config);
  }

  @Test
  void aNodeThatExitsBeforeItIsReadyFailsWithItsStatusAndAllItsOutput() {
    List<String> output = List.of("error: unexpected argument '--data-bind' found", "usage");
    FakeProcessSpawner spawn = new FakeProcessSpawner(new FakeDevProcess(output, false, 2));

    NodeLaunchError error = assertThrows(NodeLaunchError.class, () -> starter(spawn).start(BINARY));

    assertEquals(
        """
        it exited with status 2 before it was ready; its output:
        error: unexpected argument '--data-bind' found
        usage\
        """,
        error.getMessage());
  }

  @Test
  void aNodeThatSaysNothingWithinTheBoundIsKilledAndTheFailureSaysSo() {
    FakeDevProcess process = new FakeDevProcess(List.of("banner"), true, 0);
    FakeProcessSpawner spawn = new FakeProcessSpawner(process);

    NodeLaunchError error = assertThrows(NodeLaunchError.class, () -> starter(spawn).start(BINARY));

    assertEquals(
        "it did not say it was ready within 400 ms; its output so far:\nbanner",
        error.getMessage());
    assertTrue(process.killed);
  }

  @Test
  void aNodeThatKeepsTalkingWithoutSayingItIsReadyFailsOnceTheBoundHasPassedOnTheClock() {
    List<String> lines = List.of("banner", "still starting", "still starting", "still starting");
    FakeDevProcess process = new FakeDevProcess(lines, false, 0, Duration.ofMillis(150));
    FakeProcessSpawner spawn = new FakeProcessSpawner(process);

    NodeLaunchError error = assertThrows(NodeLaunchError.class, () -> starter(spawn).start(BINARY));

    assertEquals(
        "it did not say it was ready within 400 ms; its output so far:\n"
            + "banner\nstill starting\nstill starting",
        error.getMessage());
    assertTrue(process.killed);
  }

  @Test
  void aNodeThatIsReadyWithoutNamingBothPortsFails() {
    List<String> lines = List.of(bound("control", "127.0.0.1:39487", null), READY);
    FakeProcessSpawner spawn = new FakeProcessSpawner(new FakeDevProcess(lines, false, 0));

    NodeLaunchError error = assertThrows(NodeLaunchError.class, () -> starter(spawn).start(BINARY));

    assertEquals(
        "it said it was ready without naming the ports it bound for the listener `dev` and the "
            + "control port; its output:\n"
            + bound("control", "127.0.0.1:39487", null)
            + "\n"
            + READY,
        error.getMessage());
  }

  @Test
  void aBinaryThatCannotBeRunFailsWithTheOperatingSystemsReason() {
    IOException refusal = new IOException("Cannot run program \"/opt/ostrel\": error=2");
    FakeProcessSpawner spawn =
        new FakeProcessSpawner(new FakeDevProcess(List.of(), false, 0), refusal);

    NodeLaunchError error = assertThrows(NodeLaunchError.class, () -> starter(spawn).start(BINARY));

    assertEquals("it could not be run: " + refusal.getMessage(), error.getMessage());
  }

  @Test
  void theConfigIsRemovedWhenTheNodeFailsToStartAndWhenItStops() {
    FakeProcessSpawner failing = new FakeProcessSpawner(new FakeDevProcess(List.of(), false, 1));
    assertThrows(NodeLaunchError.class, () -> starter(failing).start(BINARY));
    assertFalse(Files.exists(Path.of(failing.argv.get(failing.argv.indexOf("--config") + 1))));

    FakeProcessSpawner spawn = new FakeProcessSpawner(new FakeDevProcess(STARTED, false, 0));
    RunningNode running = starter(spawn).start(BINARY);
    Path config = Path.of(spawn.argv.get(spawn.argv.indexOf("--config") + 1));
    assertTrue(Files.exists(config));
    running.stop();
    assertFalse(Files.exists(config));
  }

  @Test
  void stoppingTerminatesTheNode() {
    FakeDevProcess process = new FakeDevProcess(STARTED, false, 0);
    FakeProcessSpawner spawn = new FakeProcessSpawner(process);

    starter(spawn).start(BINARY).stop();

    assertTrue(process.terminated);
    assertFalse(process.killed);
  }

  @Test
  void theBinaryOfAnotherSourceIsRefused() {
    NodeSource.Image other = new NodeSource.Image("ostrel:dev", "OSTREL_IMAGE=ostrel:dev");

    IllegalArgumentException error =
        assertThrows(
            IllegalArgumentException.class,
            () ->
                starter(new FakeProcessSpawner(new FakeDevProcess(List.of(), false, 0)))
                    .start(other));

    assertEquals(
        "a binary starter runs `OSTREL_BIN` only, not OSTREL_IMAGE=ostrel:dev", error.getMessage());
  }
}
