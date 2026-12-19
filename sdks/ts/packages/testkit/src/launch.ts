export const CONTAINER_DATA_PORT = 7700;
export const CONTAINER_CONTROL_PORT = 7790;

export interface Ports {
  readonly data: number;
  readonly control: number;
  readonly ops: number;
}

/** The config of a dev node on the ports it is given, each bound on loopback. */
export function binaryConfig(ports: Ports): string {
  return [
    'cluster:',
    '  name: dev',
    'backend:',
    '  kind: memory',
    'listeners:',
    '  - name: dev',
    '    kind: grpc',
    `    bind: 127.0.0.1:${String(ports.data)}`,
    'control:',
    `  bind: 127.0.0.1:${String(ports.control)}`,
    'ops:',
    `  bind: 127.0.0.1:${String(ports.ops)}`,
    '',
  ].join('\n');
}

/** The arguments of `docker` that run the dev node of an image and publish its data and control ports on loopback. */
export function containerRunArguments(image: string, name: string): string[] {
  return [
    'run',
    '--detach',
    '--rm',
    '--name',
    name,
    '--publish',
    `127.0.0.1::${String(CONTAINER_DATA_PORT)}`,
    '--publish',
    `127.0.0.1::${String(CONTAINER_CONTROL_PORT)}`,
    image,
    'dev',
    '--data-bind',
    `0.0.0.0:${String(CONTAINER_DATA_PORT)}`,
    '--control-bind',
    `0.0.0.0:${String(CONTAINER_CONTROL_PORT)}`,
  ];
}

/** The host port the first line of an answer of `docker port` names. */
export function portOfDockerAnswer(answer: string): number {
  const line = answer.split('\n', 1).join('');
  const port = /:(\d+)$/u.exec(line)?.[1];
  if (port === undefined) {
    throw new Error(`docker published no port: \`${line}\``);
  }
  return Number(port);
}
