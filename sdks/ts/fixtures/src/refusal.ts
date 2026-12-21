/**
 * The message a node gave when it refused, read out of what the TypeScript SDK reports, so that the languages of the
 * matrix print the same line for the same refusal. A refused call carries the node's message as the detail of its
 * outcome, and a refused Session as the node message of its `ServeError`; nothing reads prose.
 */
import { OstrelCallError, ServeError } from '@naharoo/ostrel-sdk';

function messageOf(failed: unknown): string {
  return failed instanceof Error ? failed.message : String(failed);
}

/** What a fixture says of a call that did not complete: the node's own message where the outcome carries one. */
export function saidOfCall(failed: unknown): string {
  if (failed instanceof OstrelCallError) {
    const { failure } = failed;
    if (failure.kind === 'ostrel' && failure.detail !== undefined && failure.detail !== '') {
      return failure.detail;
    }
  }
  return messageOf(failed);
}

/** What a fixture says of a responder that never became ready: the node's own message where it refused the Session. */
export function saidOfServing(failed: unknown): string {
  if (
    failed instanceof ServeError &&
    failed.nodeMessage !== undefined &&
    failed.nodeMessage !== ''
  ) {
    return failed.nodeMessage;
  }
  return messageOf(failed);
}
