package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Optional;
import java.util.function.BiFunction;
import java.util.function.Function;
import org.junit.jupiter.api.Test;
import org.testcontainers.containers.wait.strategy.LogMessageWaitStrategy;
import org.testcontainers.containers.wait.strategy.WaitStrategy;

class ContainerStarterTest {
  private static final NodeSource.Image IMAGE =
      new NodeSource.Image("ostrel:0.1.0", "OSTREL_IMAGE=ostrel:0.1.0");

  private static final class FakeDevContainer implements DevContainer {
    final String image;
    int[] exposed = new int[0];
    List<String> command = List.of();
    WaitStrategy strategy;
    boolean started;
    int stopped;
    RuntimeException startError;
    String logs = "out\nerr";

    FakeDevContainer(String image) {
      this.image = image;
    }

    @Override
    public DevContainer withExposedPorts(int... ports) {
      exposed = ports;
      return this;
    }

    @Override
    public DevContainer withCommand(List<String> command) {
      this.command = command;
      return this;
    }

    @Override
    public DevContainer waitingFor(WaitStrategy strategy) {
      this.strategy = strategy;
      return this;
    }

    @Override
    public DevContainer start() {
      started = true;
      if (startError != null) {
        throw startError;
      }
      return this;
    }

    @Override
    public String getHost() {
      return "172.17.0.1";
    }

    @Override
    public int getMappedPort(int originalPort) {
      return originalPort == DevNodeProtocol.CONTAINER_DATA_PORT ? 55000 : 55001;
    }

    @Override
    public String getLogs() {
      return logs;
    }

    @Override
    public void stop() {
      stopped++;
    }
  }

  private static final class FakeContainers implements Function<String, DevContainer> {
    final List<FakeDevContainer> made = new ArrayList<>();
    RuntimeException startError;

    @Override
    public DevContainer apply(String image) {
      FakeDevContainer container = new FakeDevContainer(image);
      container.startError = startError;
      made.add(container);
      return container;
    }
  }

  private static final class Strategies implements BiFunction<String, Duration, WaitStrategy> {
    final List<String> messages = new ArrayList<>();
    final List<Duration> timeouts = new ArrayList<>();
    final List<WaitStrategy> made = new ArrayList<>();

    @Override
    public WaitStrategy apply(String message, Duration within) {
      messages.add(message);
      timeouts.add(within);
      WaitStrategy strategy = new LogMessageWaitStrategy().withRegEx(message).withTimes(1);
      made.add(strategy);
      return strategy;
    }
  }

  private static ContainerStarter starter(FakeContainers containers) {
    return starter(containers, new Strategies());
  }

  private static ContainerStarter starter(FakeContainers containers, Strategies strategies) {
    return new ContainerStarter(containers, strategies, Duration.ofSeconds(7));
  }

  @Test
  void aContainerRunsDevPublishingTheDataAndTheControlPort() {
    FakeContainers containers = new FakeContainers();
    Strategies strategies = new Strategies();

    starter(containers, strategies).start(IMAGE);

    FakeDevContainer made = containers.made.get(0);
    assertEquals(1, containers.made.size());
    assertArrayEquals(new int[] {7700, 7790}, made.exposed);
    assertEquals(
        List.of("dev", "--data-bind", "0.0.0.0:7700", "--control-bind", "0.0.0.0:7790"),
        made.command);
    assertTrue(made.started);
    assertEquals(List.of(DevNodeProtocol.readyMessage()), strategies.messages);
    assertEquals(List.of(Duration.ofSeconds(7)), strategies.timeouts);
    assertSame(strategies.made.get(0), made.strategy);
  }

  @Test
  void theNodeIsReachedOnTheHostAndThePortsDockerMapped() {
    FakeContainers containers = new FakeContainers();

    RunningNode running = starter(containers).start(IMAGE);

    assertEquals(new Endpoints("172.17.0.1", 55000, 55001), running.endpoints());
    assertEquals("ostrel:0.1.0", containers.made.get(0).image);
  }

  @Test
  void stoppingRemovesTheContainer() {
    FakeContainers containers = new FakeContainers();

    starter(containers).start(IMAGE).stop();

    assertEquals(1, containers.made.get(0).stopped);
  }

  @Test
  void aContainerThatFailsToStartReportsTheErrorAndItsLogsAndIsRemoved() {
    FakeContainers containers = new FakeContainers();
    containers.startError = new IllegalStateException("Container exited (status: exited)");

    NodeLaunchError error =
        assertThrows(NodeLaunchError.class, () -> starter(containers).start(IMAGE));

    assertEquals(
        "IllegalStateException: Container exited (status: exited); its output:\nout\nerr",
        error.getMessage());
    assertEquals(1, containers.made.get(0).stopped);
  }

  @Test
  void anImageSourceIsTheOnlyOneAContainerStarterTakes() {
    NodeSource.Binary other = new NodeSource.Binary("/opt/ostrel", "OSTREL_BIN=/opt/ostrel");

    IllegalArgumentException error =
        assertThrows(
            IllegalArgumentException.class, () -> starter(new FakeContainers()).start(other));

    assertEquals(
        "a container starter runs an image, not OSTREL_BIN=/opt/ostrel", error.getMessage());
  }

  private static final class Probes implements PortProbe {
    final List<String> attempts = new ArrayList<>();
    final int refusals;
    final int neverAnswered;

    Probes(int refusals, int neverAnswered) {
      this.refusals = refusals;
      this.neverAnswered = neverAnswered;
    }

    @Override
    public Optional<String> unanswered(String host, int port) {
      String address = host + ":" + port;
      long before = attempts.stream().filter(address::equals).count();
      attempts.add(address);
      return port != neverAnswered && before >= refusals
          ? Optional.empty()
          : Optional.of("refused " + (before + 1));
    }
  }

  private static final class ManualClock implements PollClock {
    long now;
    int pauses;

    @Override
    public long nanoTime() {
      return now;
    }

    @Override
    public void pause() {
      pauses++;
      now += Duration.ofMillis(25).toNanos();
    }
  }

  @Test
  void theNodeIsNotTakenAsReadyUntilBothPublishedPortsAnswer() {
    FakeContainers containers = new FakeContainers();
    Probes probes = new Probes(3, -1);
    ManualClock clock = new ManualClock();

    RunningNode running =
        new ContainerStarter(containers, new Strategies(), Duration.ofSeconds(7), probes, clock)
            .start(IMAGE);

    assertEquals(new Endpoints("172.17.0.1", 55000, 55001), running.endpoints());
    assertEquals(4, probes.attempts.stream().filter("172.17.0.1:55000"::equals).count());
    assertEquals(4, probes.attempts.stream().filter("172.17.0.1:55001"::equals).count());
    assertEquals(6, clock.pauses);
  }

  @Test
  void
      aPublishedPortThatNeverAnswersFailsNamingItAndWhatItLastFoundWithTheLogsAndTheContainerIsRemoved() {
    FakeContainers containers = new FakeContainers();
    Probes probes = new Probes(0, 55001);
    ManualClock clock = new ManualClock();
    ContainerStarter starter =
        new ContainerStarter(containers, new Strategies(), Duration.ofSeconds(7), probes, clock);

    NodeLaunchError error = assertThrows(NodeLaunchError.class, () -> starter.start(IMAGE));

    assertEquals(
        "the published port 172.17.0.1:55001 gave no reply within PT7S; the last attempt found: refused 281; its output:\nout\nerr",
        error.getMessage());
    assertEquals(1, containers.made.get(0).stopped);
  }

  @Test
  void bothPortsShareOneBoundSoASlowFirstPortLeavesTheSecondLessTime() {
    ManualClock clock = new ManualClock();
    Probes probes = new Probes(100, 55001);
    ContainerStarter starter =
        new ContainerStarter(
            new FakeContainers(), new Strategies(), Duration.ofSeconds(7), probes, clock);

    assertThrows(NodeLaunchError.class, () -> starter.start(IMAGE));

    assertEquals(280, clock.pauses);
    assertEquals(Duration.ofSeconds(7).toNanos(), clock.now);
  }
}
