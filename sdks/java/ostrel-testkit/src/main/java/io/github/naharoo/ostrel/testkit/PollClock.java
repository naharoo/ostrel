package io.github.naharoo.ostrel.testkit;

/** The time a wait for a condition is bounded by, and the pause between two looks at it. */
interface PollClock {
  long nanoTime();

  void pause() throws InterruptedException;

  /**
   * The clock of the machine.
   *
   * @return the clock
   */
  static PollClock real() {
    return new PollClock() {
      @Override
      public long nanoTime() {
        return System.nanoTime();
      }

      @Override
      public void pause() throws InterruptedException {
        Thread.sleep(25);
      }
    };
  }
}
