package io.github.naharoo.ostrel.testkit;

import java.time.Duration;
import java.util.Optional;
import java.util.function.BiFunction;
import java.util.function.Function;
import java.util.regex.Pattern;
import org.testcontainers.containers.wait.strategy.Wait;
import org.testcontainers.containers.wait.strategy.WaitStrategy;

/**
 * Runs `OSTREL_IMAGE`, or the released image, as `ostrel dev`, through Testcontainers, ready when
 * it says so.
 */
final class ContainerStarter implements NodeStarter {
  private static final Duration DEFAULT_READY_WITHIN = Duration.ofSeconds(60);

  private final Function<String, DevContainer> containers;
  private final BiFunction<String, Duration, WaitStrategy> strategy;
  private final Duration readyWithin;
  private final PortProbe probe;
  private final PollClock clock;

  ContainerStarter() {
    this(
        GenericDevContainer::new,
        ContainerStarter::logStrategy,
        DEFAULT_READY_WITHIN,
        PortProbe.real(),
        PollClock.real());
  }

  ContainerStarter(
      Function<String, DevContainer> containers,
      BiFunction<String, Duration, WaitStrategy> strategy,
      Duration readyWithin) {
    this(containers, strategy, readyWithin, (host, port) -> Optional.empty(), PollClock.real());
  }

  ContainerStarter(
      Function<String, DevContainer> containers,
      BiFunction<String, Duration, WaitStrategy> strategy,
      Duration readyWithin,
      PortProbe probe,
      PollClock clock) {
    this.containers = containers;
    this.strategy = strategy;
    this.readyWithin = readyWithin;
    this.probe = probe;
    this.clock = clock;
  }

  /**
   * Waits for the line the node logs once it is ready, and fails when the container exits first.
   */
  static WaitStrategy logStrategy(String message, Duration within) {
    return Wait.forLogMessage(".*" + Pattern.quote(message) + ".*\\n", 1)
        .withStartupTimeout(within);
  }

  @Override
  public RunningNode start(NodeSource source) {
    NodeSource.Image image = requireImage(source);
    DevContainer container =
        containers
            .apply(image.reference())
            .withExposedPorts(
                DevNodeProtocol.CONTAINER_DATA_PORT, DevNodeProtocol.CONTAINER_CONTROL_PORT)
            .withCommand(DevNodeProtocol.containerCommand())
            .waitingFor(strategy.apply(DevNodeProtocol.readyMessage(), readyWithin));
    try {
      container.start();
    } catch (RuntimeException failure) {
      String output = container.getLogs();
      container.stop();
      throw new NodeLaunchError(
          failure.getClass().getSimpleName()
              + ": "
              + failure.getMessage()
              + "; its output:\n"
              + output);
    }
    Endpoints endpoints =
        new Endpoints(
            container.getHost(),
            container.getMappedPort(DevNodeProtocol.CONTAINER_DATA_PORT),
            container.getMappedPort(DevNodeProtocol.CONTAINER_CONTROL_PORT));
    try {
      untilAnswering(endpoints);
    } catch (NodeLaunchError failure) {
      String output = container.getLogs();
      container.stop();
      throw new NodeLaunchError(failure.getMessage() + "; its output:\n" + output);
    }
    return new RunningContainer(container, endpoints);
  }

  /**
   * The line a node prints says it is ready; the host reaches it by a published port, which the
   * Docker host opens a moment after and whose forwarder accepts a connection before the node
   * behind it is served, so each port is waited on until a request put to it is answered, within
   * one bound for both.
   */
  private void untilAnswering(Endpoints endpoints) {
    long deadline = clock.nanoTime() + readyWithin.toNanos();
    untilAnswering(endpoints.host(), endpoints.dataPort(), deadline);
    untilAnswering(endpoints.host(), endpoints.controlPort(), deadline);
  }

  private void untilAnswering(String host, int port, long deadline) {
    Optional<String> found = probe.unanswered(host, port);
    while (found.isPresent()) {
      if (clock.nanoTime() - deadline >= 0) {
        throw new NodeLaunchError(
            "the published port "
                + host
                + ":"
                + port
                + " gave no reply within "
                + readyWithin
                + "; the last attempt found: "
                + found.get());
      }
      try {
        clock.pause();
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new NodeLaunchError("interrupted while waiting for " + host + ":" + port);
      }
      found = probe.unanswered(host, port);
    }
  }

  private static NodeSource.Image requireImage(NodeSource source) {
    if (source instanceof NodeSource.Image image) {
      return image;
    }
    throw new IllegalArgumentException(
        "a container starter runs an image, not " + source.describe());
  }

  private record RunningContainer(DevContainer container, Endpoints endpoints)
      implements RunningNode {
    @Override
    public void stop() {
      container.stop();
    }
  }
}
