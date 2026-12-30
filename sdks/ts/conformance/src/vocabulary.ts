/**
 * The arguments each command of the vocabulary lists, and the refusal of any other.
 *
 * A driver that ignores an argument it does not know answers a scenario written for a primitive it
 * has never implemented, and answers it `ok`. The table is read from `sdks/conformance/vocabulary.md`
 * and `sdks/conformance/PROTOCOL.md`, which are what a driver is written from; a command whose
 * arguments change there changes here in the same commit.
 */

/** What a line carries whichever command it is; `id` and `cmd` are taken off before a command runs. */
const ENVELOPE = ['trace'];

/** The arguments a call is built from, shared by the commands that start one. */
const CALL = [
  'op',
  'payload',
  'opening',
  'first_item',
  'timeout_ms',
  'key',
  'dedup',
  'user_token',
  'target_group',
  'metadata',
  'request_type',
];

export const ARGUMENTS: Readonly<Record<string, readonly string[]>> = {
  connect: ['assertion', 'client_id'],
  advance: ['ms'],
  asleep: ['wait', 'count', 'began'],
  waits: [],
  jitter: ['draw'],
  call: CALL,
  start: [...CALL, 'handle'],
  attach: ['call_id', 'handle', 'timeout_ms', 'expecting'],
  result: ['handle', 'progress'],
  cancel: ['handle', 'reason'],
  detach: ['handle'],
  cancel_call: ['call_id', 'reason'],
  cancel_by_key: ['op', 'key', 'reason'],
  status: ['call_id', 'with_result'],
  start_broadcast: [...CALL, 'handle'],
  attach_broadcast: ['call_id', 'handle'],
  next_branch: ['handle'],
  collect_broadcast: ['handle'],
  open_stream: [...CALL, 'pattern', 'stream'],
  send_item: ['stream', 'item'],
  close_sender: ['stream'],
  drop_sender: ['stream'],
  next_item: ['stream'],
  stream_response: ['stream'],
  cancel_stream: ['stream', 'reason'],
  serve: ['as', 'ops', 'group', 'capacity', 'drain_timeout_ms', 'labels', 'and'],
  ready: ['serve'],
  shutdown: ['serve'],
  served: ['serve'],
  release: ['gate'],
  reports: ['count'],
  warned: [],
};

/**
 * Why `args` is refused, or `undefined` when every argument of them is one `cmd` lists.
 *
 * A command the table does not name is left alone: the dispatcher answers it `unknown_command`, and
 * that answer must not be pre-empted by one about its arguments.
 */
export function unknownArgument(
  cmd: string,
  args: Readonly<Record<string, unknown>>,
): string | undefined {
  const listed = ARGUMENTS[cmd];
  if (listed === undefined) {
    return undefined;
  }
  const known = new Set([...listed, ...ENVELOPE]);
  const unknown = Object.keys(args)
    .filter((name) => !known.has(name))
    .sort();
  if (unknown.length === 0) {
    return undefined;
  }
  return `${unknown.map((name) => `\`${name}\``).join(', ')} is not an argument of \`${cmd}\``;
}
