package io.github.naharoo.ostrel.sdk;

/** What submitting or attaching to a call settled: a call that runs, or how it had ended. */
sealed interface Started {
  /** A call Ostrel accepted, which is followed to its end. */
  record Running(RunningCall running) implements Started {}

  /** A call that ended before it could be followed, which includes one that could not be sent. */
  record Finished(
      Completion completion,
      java.util.List<io.github.naharoo.ostrel.sdk.wire.BranchResult> received,
      java.util.List<io.github.naharoo.ostrel.sdk.wire.BranchResult> listed)
      implements Started {
    public Finished {
      received = java.util.List.copyOf(received);
      listed = java.util.List.copyOf(listed);
    }

    Finished(Completion completion) {
      this(completion, java.util.List.of(), java.util.List.of());
    }
  }
}
