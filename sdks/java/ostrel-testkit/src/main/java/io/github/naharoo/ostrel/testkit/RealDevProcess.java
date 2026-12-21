package io.github.naharoo.ostrel.testkit;

import java.io.BufferedReader;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/**
 * A real child process, whose combined output a background thread pumps into a queue a wait can
 * poll with a bound.
 */
final class RealDevProcess implements DevProcess {
  private static final Object ENDED = new Object();

  private final Process process;
  private final BlockingQueue<Object> lines = new LinkedBlockingQueue<>();
  private volatile boolean ended;

  private RealDevProcess(Process process) {
    this.process = process;
    Thread pump = new Thread(this::pump, "ostrel-testkit-output");
    pump.setDaemon(true);
    pump.start();
  }

  static DevProcess spawn(List<String> argv) throws IOException {
    return new RealDevProcess(new ProcessBuilder(argv).redirectErrorStream(true).start());
  }

  private void pump() {
    try (BufferedReader reader = process.inputReader(StandardCharsets.UTF_8)) {
      String line;
      while ((line = reader.readLine()) != null) {
        lines.add(line);
      }
    } catch (IOException ignoredStreamEndedAbnormally) {
      // treated the same as the output ending cleanly: the sentinel below is added either way.
    } finally {
      lines.add(ENDED);
    }
  }

  @Override
  public LineOutcome nextLine(Duration timeout) throws InterruptedException {
    if (ended) {
      return new LineOutcome.Ended();
    }
    Object next = lines.poll(Math.max(timeout.toMillis(), 0), TimeUnit.MILLISECONDS);
    if (next == null) {
      return new LineOutcome.TimedOut();
    }
    if (next == ENDED) {
      ended = true;
      return new LineOutcome.Ended();
    }
    return new LineOutcome.Line((String) next);
  }

  @Override
  public void terminate() {
    process.destroy();
  }

  @Override
  public void kill() {
    process.destroyForcibly();
  }

  @Override
  public ExitOutcome waitFor(Duration timeout) throws InterruptedException {
    return process.waitFor(Math.max(timeout.toMillis(), 0), TimeUnit.MILLISECONDS)
        ? new ExitOutcome.Exited(process.exitValue())
        : new ExitOutcome.TimedOut();
  }
}
