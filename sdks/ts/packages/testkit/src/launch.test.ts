import { describe, expect, it } from 'vitest';

import {
  CONTAINER_CONTROL_PORT,
  CONTAINER_DATA_PORT,
  binaryConfig,
  boundPorts,
  containerHost,
  saysReady,
  containerRunArguments,
  portOfDockerAnswer,
} from './launch.js';

describe('the config of a node started from a binary', () => {
  it('binds the one data listener, the control port and the ops port to port zero on loopback, for the node to choose', () => {
    expect(binaryConfig()).toBe(
      [
        'cluster:',
        '  name: dev',
        'backend:',
        '  kind: memory',
        'listeners:',
        '  - name: dev',
        '    kind: grpc',
        '    bind: 127.0.0.1:0',
        'control:',
        '  bind: 127.0.0.1:0',
        'ops:',
        '  bind: 127.0.0.1:0',
        '',
      ].join('\n'),
    );
  });
});

const bound = (port: string, address: string, listener?: string): string =>
  JSON.stringify({
    msg: 'this node bound a port',
    port,
    address,
    ...(listener === undefined ? {} : { listener }),
  });

describe('the ports a node says it bound', () => {
  it('are the ports of the control port and of the listener dev, once both are said', () => {
    expect(
      boundPorts([
        bound('ops', '127.0.0.1:41001'),
        bound('control', '127.0.0.1:41002'),
        bound('listener', '127.0.0.1:41003', 'dev'),
      ]),
    ).toEqual({ data: 41003, control: 41002 });
  });

  it('are not known while the control port is still unsaid', () => {
    expect(boundPorts([bound('listener', '127.0.0.1:41003', 'dev')])).toBeUndefined();
  });

  it('are not known while the data listener is still unsaid', () => {
    expect(boundPorts([bound('control', '127.0.0.1:41002')])).toBeUndefined();
  });

  it('ignore a listener of another name, other lines and lines that are no JSON', () => {
    expect(
      boundPorts([
        'not json',
        'null',
        '7',
        '[1]',
        JSON.stringify({ msg: 'this node is ready' }),
        bound('listener', '127.0.0.1:41009', 'other'),
        bound('control', '127.0.0.1:41002'),
        bound('listener', '127.0.0.1:41003', 'dev'),
      ]),
    ).toEqual({ data: 41003, control: 41002 });
  });

  it('read the port of an IPv6 address too', () => {
    expect(
      boundPorts([bound('control', '[::1]:41002'), bound('listener', '[::1]:41003', 'dev')]),
    ).toEqual({ data: 41003, control: 41002 });
  });

  it('are not known from a line whose address has no port', () => {
    expect(
      boundPorts([bound('control', 'localhost'), bound('listener', '127.0.0.1:41003', 'dev')]),
    ).toBeUndefined();
  });
});

describe('the container of a node started from an image', () => {
  it('is detached, left for the kit to remove so that what the node said survives its exit, publishes the data and control ports on loopback and runs the dev node bound beyond loopback', () => {
    expect(containerRunArguments('ostrel:0.1.0', 'ostrel-testkit-abc')).toEqual([
      'run',
      '--detach',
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

describe('the line a node says when it is ready', () => {
  it('is the message this node is ready, among whatever else it said', () => {
    expect(
      saysReady(['not json', '{"msg":"this node bound a port"}', '{"msg":"this node is ready"}']),
    ).toBe(true);
  });

  it('is not any other message, nor text that merely contains it', () => {
    expect(saysReady([])).toBe(false);
    expect(
      saysReady(['this node is ready', '[1]', 'null', '{"msg":"this node is not ready"}']),
    ).toBe(false);
  });
});

describe('the host a container of a node is reached on', () => {
  it('is loopback, and the ports are published on loopback only, where docker is local', () => {
    expect(containerHost({})).toEqual({ host: '127.0.0.1', publishOn: '127.0.0.1' });
    expect(containerHost({ DOCKER_HOST: 'unix:///var/run/docker.sock' })).toEqual({
      host: '127.0.0.1',
      publishOn: '127.0.0.1',
    });
    expect(containerHost({ DOCKER_HOST: 'npipe:////./pipe/docker_engine' })).toEqual({
      host: '127.0.0.1',
      publishOn: '127.0.0.1',
    });
  });

  it.each([
    ['tcp://dind.example:2375', 'dind.example'],
    ['tcp://10.1.2.3:2376', '10.1.2.3'],
    ['tcp://[::1]:2375', '::1'],
    ['ssh://builder@build-host', 'build-host'],
  ])('is the host of DOCKER_HOST %s, published on every interface', (value, host) => {
    expect(containerHost({ DOCKER_HOST: value })).toEqual({ host, publishOn: '0.0.0.0' });
  });

  it('is TESTCONTAINERS_HOST_OVERRIDE where it is set, whatever DOCKER_HOST says, as for the other kits', () => {
    expect(
      containerHost({
        TESTCONTAINERS_HOST_OVERRIDE: '172.17.0.1',
        DOCKER_HOST: 'tcp://dind.example:2375',
      }),
    ).toEqual({ host: '172.17.0.1', publishOn: '0.0.0.0' });
  });

  it('is the default where the variables are empty', () => {
    expect(containerHost({ TESTCONTAINERS_HOST_OVERRIDE: '', DOCKER_HOST: '' })).toEqual({
      host: '127.0.0.1',
      publishOn: '127.0.0.1',
    });
  });

  it('is refused where DOCKER_HOST is not an address, and says so', () => {
    expect(() => containerHost({ DOCKER_HOST: 'not an address' })).toThrow(
      new Error('DOCKER_HOST is not an address: `not an address`'),
    );
    expect(() => containerHost({ DOCKER_HOST: 'tcp://' })).toThrow(
      new Error('DOCKER_HOST is not an address: `tcp://`'),
    );
  });

  it('publishes the ports of the container where it is told to', () => {
    expect(containerRunArguments('ostrel:0.1.0', 'n', '0.0.0.0').slice(4, 8)).toEqual([
      '--publish',
      `0.0.0.0::${String(CONTAINER_DATA_PORT)}`,
      '--publish',
      `0.0.0.0::${String(CONTAINER_CONTROL_PORT)}`,
    ]);
  });
});
