import { describe, expect, it } from 'vitest';

import {
  CONTAINER_CONTROL_PORT,
  CONTAINER_DATA_PORT,
  binaryConfig,
  containerRunArguments,
  portOfDockerAnswer,
} from './launch.js';

describe('the config of a node started from a binary', () => {
  it('binds the one data listener, the control port and the ops port to the ports it is given on loopback', () => {
    expect(binaryConfig({ data: 1111, control: 2222, ops: 3333 })).toBe(
      [
        'cluster:',
        '  name: dev',
        'backend:',
        '  kind: memory',
        'listeners:',
        '  - name: dev',
        '    kind: grpc',
        '    bind: 127.0.0.1:1111',
        'control:',
        '  bind: 127.0.0.1:2222',
        'ops:',
        '  bind: 127.0.0.1:3333',
        '',
      ].join('\n'),
    );
  });
});

describe('the container of a node started from an image', () => {
  it('is detached, removed when it stops, publishes the data and control ports on loopback and runs the dev node bound beyond loopback', () => {
    expect(containerRunArguments('ostrel:0.1.0', 'ostrel-testkit-abc')).toEqual([
      'run',
      '--detach',
      '--rm',
      '--name',
      'ostrel-testkit-abc',
      '--publish',
      `127.0.0.1::${String(CONTAINER_DATA_PORT)}`,
      '--publish',
      `127.0.0.1::${String(CONTAINER_CONTROL_PORT)}`,
      'ostrel:0.1.0',
      'dev',
      '--data-bind',
      `0.0.0.0:${String(CONTAINER_DATA_PORT)}`,
      '--control-bind',
      `0.0.0.0:${String(CONTAINER_CONTROL_PORT)}`,
    ]);
  });

  it.each([
    ['an address of IPv4', '127.0.0.1:49153\n[::]:49153\n', 49153],
    ['only an address of IPv6', '[::]:50000\n', 50000],
  ])('has the host port that docker answers with %s', (_what, answer, port) => {
    expect(portOfDockerAnswer(answer)).toBe(port);
  });

  it('has no host port where docker answers nothing readable', () => {
    expect(() => portOfDockerAnswer('')).toThrow(new Error('docker published no port: ``'));
    expect(() => portOfDockerAnswer('nonsense\n')).toThrow(
      new Error('docker published no port: `nonsense`'),
    );
  });
});
