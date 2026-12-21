package io.github.naharoo.ostrel.testkit;

import java.io.IOException;
import java.io.UncheckedIOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Optional;

/** Runs `OSTREL_BIN` as `ostrel dev`, on ports it picks itself, ready when it says so. */
final class BinaryStarter implements NodeStarter {
  private static final Duration DEFAULT_READY_WITHIN = Duration.ofSeconds(60);
  private static final Duration DEFAULT_STOP_WITHIN = Duration.ofSeconds(30);
  private static final String DATA_LISTENER = "dev";

  private final ProcessSpawner spawner;
  private final Duration readyWithin;
  private final Duration stopWithin;
  private final PollClock clock;

  BinaryStarter() {
    this(ProcessSpawner.real(), DEFAULT_READY_WITHIN, DEFAULT_STOP_WITHIN, PollClock.real());
  }

  BinaryStarter(
      ProcessSpawner spawner, Duration readyWithin, Duration stopWithin, PollClock clock) {
    this.spawner = spawner;
    this.readyWithin = readyWithin;
    this.stopWithin = stopWithin;
    this.clock = clock;
  }

  @Override
  public RunningNode start(NodeSource source) {
    NodeSource.Binary binary = requireBinary(source);
    Path directory = createTempDirectory();
    Path config = directory.resolve("ostrel.yaml");
    List<String> argv =
        List.of(
            binary.path(),
            "dev",
            "--config",
            config.toString(),
            "--data-bind",
            "127.0.0.1:0",
            "--control-bind",
            "127.0.0.1:0",
            "--log-format",
            "json");
    DevProcess process;
    try {
      Files.writeString(config, DevNodeProtocol.binaryConfig());
      process = spawner.spawn(argv);
    } catch (IOException failure) {
      deleteQuietly(directory);
      throw new NodeLaunchError("it could not be run: " + failure.getMessage());
    }
    try {
      Endpoints endpoints = untilReady(process);
      return new RunningBinary(process, directory, endpoints, stopWithin);
    } catch (RuntimeException failure) {
      killAndWait(process);
      deleteQuietly(directory);
      throw failure;
    }
  }

  private Endpoints untilReady(DevProcess process) {
    long deadline = clock.nanoTime() + readyWithin.toNanos();
    List<String> output = new ArrayList<>();
    Optional<DevNodeProtocol.BoundPorts> ports = Optional.empty();
    while (true) {
      long remaining = deadline - clock.nanoTime();
      if (remaining <= 0) {
        throw notReadyInTime(output);
      }
      DevProcess.LineOutcome outcome = nextLine(process, Duration.ofNanos(remaining));
      switch (outcome) {
        case DevProcess.LineOutcome.Line line -> {
          output.add(line.text());
          if (ports.isEmpty()) {
            ports = DevNodeProtocol.boundPorts(output);
          }
          if (DevNodeProtocol.isReady(line.text())) {
            return readyEndpoints(ports, output);
          }
        }
        case DevProcess.LineOutcome.Ended ignored -> throw exitedBeforeReady(process, output);
        case DevProcess.LineOutcome.TimedOut ignored -> throw notReadyInTime(output);
      }
    }
  }

  private static Endpoints readyEndpoints(
      Optional<DevNodeProtocol.BoundPorts> ports, List<String> output) {
    DevNodeProtocol.BoundPorts bound =
        ports.orElseThrow(() ->
            new NodeLaunchError(
                "it said it was ready without naming the ports it bound for the listener `"
                    + DATA_LISTENER
                    + "` and the control port; its output:\n"
                    + joined(output)));
    return new Endpoints("127.0.0.1", bound.data(), bound.control());
  }

  private NodeLaunchError notReadyInTime(List<String> output) {
    return new NodeLaunchError(
        "it did not say it was ready within "
            + readyWithin.toMillis()
            + " ms; its output so far:\n"
            + joined(output));
  }

  private NodeLaunchError exitedBeforeReady(DevProcess process, List<String> output) {
    DevProcess.ExitOutcome exit = waitExit(process);
    String status =
        switch (exit) {
          case DevProcess.ExitOutcome.Exited exited -> "status " + exited.code();
          case DevProcess.ExitOutcome.TimedOut ignored ->
              "no status within the time it was given to exit";
        };
    return new NodeLaunchError(
        "it exited with " + status + " before it was ready; its output:\n" + joined(output));
  }

  private DevProcess.ExitOutcome waitExit(DevProcess process) {
    try {
      return process.waitFor(stopWithin);
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      return new DevProcess.ExitOutcome.TimedOut();
    }
  }

  private static DevProcess.LineOutcome nextLine(DevProcess process, Duration timeout) {
    try {
      return process.nextLine(timeout);
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      return new DevProcess.LineOutcome.TimedOut();
    }
  }

  private void killAndWait(DevProcess process) {
    process.kill();
    waitExit(process);
  }

  private static NodeSource.Binary requireBinary(NodeSource source) {
    if (source instanceof NodeSource.Binary binary) {
      return binary;
    }
    throw new IllegalArgumentException(
        "a binary starter runs `OSTREL_BIN` only, not " + source.describe());
  }

  private static Path createTempDirectory() {
    try {
      return Files.createTempDirectory("ostrel-testkit-");
    } catch (IOException failure) {
      throw new UncheckedIOException(failure);
    }
  }

  private static void deleteQuietly(Path directory) {
    try (var walk = Files.walk(directory)) {
      walk.sorted(Comparator.reverseOrder()).forEach(BinaryStarter::deleteFileQuietly);
    } catch (IOException ignoredDirectoryAlreadyGone) {
      // nothing left to remove
    }
  }

  private static void deleteFileQuietly(Path path) {
    try {
      Files.delete(path);
    } catch (IOException ignoredAlreadyGone) {
      // nothing left to remove
    }
  }

  private static String joined(List<String> output) {
    return String.join("\n", output);
  }

  private record RunningBinary(
      DevProcess process, Path directory, Endpoints endpoints, Duration stopWithin)
      implements RunningNode {
    @Override
    public void stop() {
      process.terminate();
      DevProcess.ExitOutcome exit = waitFor(process, stopWithin);
      if (exit instanceof DevProcess.ExitOutcome.TimedOut) {
        process.kill();
        waitFor(process, stopWithin);
      }
      deleteQuietly(directory);
    }

    private static DevProcess.ExitOutcome waitFor(DevProcess process, Duration within) {
      try {
        return process.waitFor(within);
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        return new DevProcess.ExitOutcome.TimedOut();
      }
    }
  }
}
