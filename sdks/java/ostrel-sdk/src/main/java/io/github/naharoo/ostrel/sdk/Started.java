package io.github.naharoo.ostrel.sdk;

/** What submitting or attaching to a call settled: a call that runs, or how it had ended. */
sealed interface Started {
  /** A call Ostrel accepted, which is followed to its end. */
  record Running(RunningCall running) implements Started {}

  /** A call that ended before it could be followed, which includes one that could not be sent. */
  record Finished(Completion completion) implements Started {}
}
