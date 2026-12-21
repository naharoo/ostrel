package io.github.naharoo.ostrel.testkit;

import java.time.Duration;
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
  private static final long PROBE_PAUSE_MILLIS = 25;

  private final Function<String, DevContainer> containers;
  private final BiFunction<String, Duration, WaitStrategy> strategy;
  private final Duration readyWithin;
  private final PortProbe probe;

  ContainerStarter() {
    this(
        GenericDevContainer::new,
        ContainerStarter::logStrategy,
        DEFAULT_READY_WITHIN,
        PortProbe.real());
  }

  ContainerStarter(
      Function<String, DevContainer> containers,
      BiFunction<String, Duration, WaitStrategy> strategy,
      Duration readyWithin) {
    this(containers, strategy, readyWithin, (host, port) -> true);
  }

  ContainerStarter(
      Function<String, DevContainer> containers,
      BiFunction<String, Duration, WaitStrategy> strategy,
      Duration readyWithin,
      PortProbe probe) {
    this.containers = containers;
    this.strategy = strategy;
    this.readyWithin = readyWithin;
    this.probe = probe;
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
      untilAccepting(endpoints.host(), endpoints.dataPort());
      untilAccepting(endpoints.host(), endpoints.controlPort());
    } catch (NodeLaunchError failure) {
      String output = container.getLogs();
      container.stop();
      throw new NodeLaunchError(failure.getMessage() + "; its output:\n" + output);
    }
    return new RunningContainer(container, endpoints);
  }

  /**
   * The line a node prints says it is ready; the host reaches it by a published port, which the
   * Docker host opens a moment after, so a port is waited on until it accepts a connection.
   */
  private void untilAccepting(String host, int port) {
    long deadline = System.nanoTime() + readyWithin.toNanos();
    while (!probe.accepts(host, port)) {
      if (System.nanoTime() >= deadline) {
        throw new NodeLaunchError(
            "the published port "
                + host
                + ":"
                + port
                + " accepted no connection within "
                + readyWithin);
      }
      try {
        Thread.sleep(PROBE_PAUSE_MILLIS);
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw new NodeLaunchError("interrupted while waiting for " + host + ":" + port);
      }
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
