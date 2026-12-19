/** The most instance labels a responder instance may declare. */
export const MAX_INSTANCE_LABELS = 16;
/** The longest instance label, name and value together, in bytes. */
export const MAX_INSTANCE_LABEL_BYTES = 256;

/** Why the labels a responder declares are refused, which the node would refuse the `Register` for too. */
export class InstanceLabelsError extends Error {
  override readonly name = 'InstanceLabelsError';
}

/** The labels of one registration, checked against the bounds a node holds a responder instance to. */
export function instanceLabels(
  labels: readonly (readonly [string, string])[],
): ReadonlyMap<string, string> {
  if (labels.length > MAX_INSTANCE_LABELS) {
    throw new InstanceLabelsError(
      `a responder instance declares ${String(labels.length)} labels, more than the ${String(MAX_INSTANCE_LABELS)} allowed`,
    );
  }
  const declared = new Map<string, string>();
  const encoder = new TextEncoder();
  for (const [name, value] of labels) {
    if (name === '') {
      throw new InstanceLabelsError('an instance label has no name');
    }
    const bytes = encoder.encode(name).length + encoder.encode(value).length;
    if (bytes > MAX_INSTANCE_LABEL_BYTES) {
      throw new InstanceLabelsError(
        `the instance label \`${name}\` is ${String(bytes)} bytes long, longer than the ${String(MAX_INSTANCE_LABEL_BYTES)} allowed`,
      );
    }
    if (declared.has(name)) {
      throw new InstanceLabelsError(`the instance label \`${name}\` is declared twice`);
    }
    declared.set(name, value);
  }
  return declared;
}
