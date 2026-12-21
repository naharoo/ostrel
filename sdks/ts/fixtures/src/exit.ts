/** Ends the process once everything written to standard output has been taken, so that a transcript is never cut. */
export async function exitAfterFlush(code: number): Promise<never> {
  await new Promise<void>((flushed) =>
    process.stdout.write('', () => {
      flushed();
    }),
  );
  process.exit(code);
}
