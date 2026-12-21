package io.github.naharoo.ostrel.testkit;

import java.util.Arrays;
import java.util.List;
import org.testcontainers.containers.GenericContainer;
import org.testcontainers.containers.wait.strategy.WaitStrategy;
import org.testcontainers.utility.DockerImageName;

/** A {@link DevContainer} of Testcontainers' own {@link GenericContainer}. */
final class GenericDevContainer implements DevContainer {
  private final GenericContainer<?> container;

  GenericDevContainer(String image) {
    container = new GenericContainer<>(DockerImageName.parse(image));
  }

  @Override
  public DevContainer withExposedPorts(int... ports) {
    container.setExposedPorts(Arrays.stream(ports).boxed().toList());
    return this;
  }

  @Override
  public DevContainer withCommand(List<String> command) {
    container.setCommand(command.toArray(String[]::new));
    return this;
  }

  @Override
  public DevContainer waitingFor(WaitStrategy strategy) {
    container.waitingFor(strategy);
    return this;
  }

  @Override
  public DevContainer start() {
    container.start();
    return this;
  }

  @Override
  public String getHost() {
    return container.getHost();
  }

  @Override
  public int getMappedPort(int originalPort) {
    return container.getMappedPort(originalPort);
  }

  @Override
  public String getLogs() {
    return container.getLogs();
  }

  @Override
  public void stop() {
    container.stop();
  }
}
