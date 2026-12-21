package io.github.naharoo.ostrel.testkit;

import java.util.List;
import org.testcontainers.containers.wait.strategy.WaitStrategy;

/** What a starter asks of Testcontainers' container class, narrowed to what it uses. */
interface DevContainer {
  DevContainer withExposedPorts(int... ports);

  DevContainer withCommand(List<String> command);

  DevContainer waitingFor(WaitStrategy strategy);

  DevContainer start();

  String getHost();

  int getMappedPort(int originalPort);

  String getLogs();

  void stop();
}
