package io.github.naharoo.ostrel.testkit;

import java.time.Duration;

/** A spawned `ostrel dev` process: its combined output, line by line, and how it is ended. */
interface DevProcess {
  /**
   * The next line of output, waiting at most `timeout`.
   *
   * @param timeout how long to wait
   * @return the line, the end of the output, or neither within `timeout`
   * @throws InterruptedException if the wait is interrupted
   */
  LineOutcome nextLine(Duration timeout) throws InterruptedException;

  /** Asks the process to end, as an orchestrator does: `SIGTERM`. */
  void terminate();

  /** Ends the process at once: `SIGKILL`. */
  void kill();

  /**
   * The exit of the process, waiting at most `timeout`.
   *
   * @param timeout how long to wait
   * @return the exit, or that it did not come within `timeout`
   * @throws InterruptedException if the wait is interrupted
   */
  ExitOutcome waitFor(Duration timeout) throws InterruptedException;

  /** What waiting for the next line of output found. */
  sealed interface LineOutcome {
    /** A line was read. */
    record Line(String text) implements LineOutcome {}

    /** The output ended: the process closed it, most often by exiting. */
    record Ended() implements LineOutcome {}

    /** Neither a line nor the end of the output came within the time given. */
    record TimedOut() implements LineOutcome {}
  }

  /** What waiting for the process to exit found. */
  sealed interface ExitOutcome {
    /** The process exited with `code`. */
    record Exited(int code) implements ExitOutcome {}

    /** The process had not exited within the time given. */
    record TimedOut() implements ExitOutcome {}
  }
}
