package io.github.naharoo.ostrel.testkit;

import java.io.IOException;
import java.util.List;

/** Runs `argv` as a child process; the seam a test replaces to run no real process. */
@FunctionalInterface
interface ProcessSpawner {
  DevProcess spawn(List<String> argv) throws IOException;

  /** Runs `argv` with its error output joined to its output, read as text. */
  static ProcessSpawner real() {
    return RealDevProcess::spawn;
  }
}
