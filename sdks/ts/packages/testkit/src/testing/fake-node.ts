import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/** The line a fake node under `early` prints once its control port has answered a request; it is not a ready line. */
export const ANSWERED = 'this fake answered a request on its control port';

/** The program a fake `ostrel` is: it reads the ports of its config and serves what a test kit asks of a dev node. */
const FAKE_OSTREL = `#!/usr/bin/env node
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

const args = process.argv.slice(2);
const config = fs.readFileSync(args[args.indexOf('--config') + 1], 'utf8');
const portOf = (pattern) => Number(pattern.exec(config)[1]);
const asked = [
  portOf(/kind: grpc\\n    bind: 127\\.0\\.0\\.1:(\\d+)/),
  portOf(/control:\\n  bind: 127\\.0\\.0\\.1:(\\d+)/),
  portOf(/ops:\\n  bind: 127\\.0\\.0\\.1:(\\d+)/),
];
if (asked.some((port) => port !== 0)) {
  console.error('the config names a port: ' + asked.join(','));
  process.exit(4);
}
const directory = path.dirname(process.argv[1]);
const log = (what) => fs.appendFileSync(path.join(directory, 'seen'), JSON.stringify(what) + '\\n');

fs.writeFileSync(path.join(directory, 'pid'), String(process.pid));
fs.writeFileSync(path.join(directory, 'args'), JSON.stringify(args));
const mode = fs.existsSync(path.join(directory, 'mode')) ? fs.readFileSync(path.join(directory, 'mode'), 'utf8') : '';
if (mode === 'exit') {
  console.error('boom: the node cannot start');
  process.exit(3);
}
if (mode === 'killed') {
  process.kill(process.pid, 'SIGKILL');
}
const say = (port, address, listener) => console.log(JSON.stringify({ msg: 'this node bound a port', port, address, ...(listener ? { listener } : {}) }));
// A port this fake holds for as long as it runs: it accepts what is dialled and answers nothing, which is
// what a node that bound its port and never answers looks like. A port taken and released instead is one
// another process can take in between, and then something else answers where the kit was told the node is.
const heldPort = () => new Promise((resolve) => {
  const server = require('node:net').createServer();
  server.listen(0, '127.0.0.1', () => resolve(server.address().port));
});
if (mode === 'portless') {
  console.log(JSON.stringify({ msg: 'this node is ready' }));
} else if (mode === 'silent') {
  heldPort().then((control) => {
    say('control', '127.0.0.1:' + control);
    say('listener', '127.0.0.1:' + control, 'dev');
  });
} else if (mode === 'dies') {
  heldPort().then((control) => {
    say('control', '127.0.0.1:' + control);
    say('listener', '127.0.0.1:' + control, 'dev');
    console.error('it went away');
    process.exit(5);
  });
} else if (mode !== 'mute') {
  // Its ports are served and its ready line is withheld for as long as it runs under 'early', which is the
  // window a node is in while it still waits for its contracts: the control port answers, the node is not ready.
  // Under 'chunked' the line is written in two pieces, the second only once the first has been handed over.
  const READY = JSON.stringify({ msg: 'this node is ready' });
  let servers = 0;
  let controlPort = 0;
  const bound = () => {
    servers += 1;
    if (servers < 2) {
      return;
    }
    if (mode === 'early') {
      // The fake asks its own control port, and says so only once that port has answered: a line that follows
      // it in the output is the proof, for whoever has read it, that the port answered before it was read.
      http.get({ host: '127.0.0.1', port: controlPort, path: '/api/v1/contracts' }, (answer) => {
        answer.resume();
        answer.on('end', () => console.log(JSON.stringify({ msg: '${ANSWERED}' })));
      });
      return;
    }
    if (mode === 'chunked') {
      process.stdout.write(READY.slice(0, 9), () => process.stdout.write(READY.slice(9) + '\\n'));
    } else {
      console.log(READY);
    }
  };
  const body = (request) => new Promise((resolve) => {
    const chunks = [];
    request.on('data', (chunk) => chunks.push(chunk));
    request.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
  });
  http.createServer(async (request, response) => {
    if (request.method === 'GET' && request.url === '/api/v1/contracts') {
      response.end('{"items":[]}');
    } else if (request.method === 'POST' && request.url === '/api/v1/contracts:push') {
      log({ push: JSON.parse(await body(request)), authorization: request.headers.authorization });
      response.setHeader('content-type', 'application/json');
      response.end(JSON.stringify({ ok: true, revision: 1 }));
    } else {
      response.statusCode = 404;
      response.end();
    }
  }).listen(0, '127.0.0.1', function () {
    say('ops', '127.0.0.1:1');
    controlPort = this.address().port;
    say('control', '127.0.0.1:' + controlPort);
    bound();
  });
  http.createServer(async (request, response) => {
    if (request.method === 'POST' && request.url === '/oauth2/token') {
      log({ token: await body(request) });
      response.setHeader('content-type', 'application/json');
      response.end(JSON.stringify({ access_token: 'dev-token', token_type: 'Bearer', expires_in: 300 }));
    } else {
      response.statusCode = 404;
      response.end();
    }
  }).listen(0, '127.0.0.1', function () {
    say('listener', '127.0.0.1:' + this.address().port, 'dev');
    bound();
  });
}
process.on('SIGTERM', () => process.exit(0));
setInterval(() => undefined, 1 << 30);
`;

/** The program a fake `docker` is: it records what it was asked and answers as a docker that published a node. */
const FAKE_DOCKER = `#!/usr/bin/env node
const fs = require('node:fs');
const path = require('node:path');

const args = process.argv.slice(2);
const directory = path.dirname(process.argv[1]);
fs.appendFileSync(path.join(directory, 'docker-calls'), JSON.stringify(args) + '\\n');
if (args[0] === 'run') {
  if (fs.existsSync(path.join(directory, 'run-fails'))) {
    console.error('docker: Error response from daemon: pull access denied');
    process.exit(125);
  }
  console.log('0123456789abcdef');
} else if (args[0] === 'port') {
  const ports = JSON.parse(fs.readFileSync(path.join(directory, 'ports'), 'utf8'));
  console.log('127.0.0.1:' + ports[args[2]]);
  console.log('[::]:' + ports[args[2]]);
} else if (args[0] === 'logs') {
  // What a container has said so far is replayed first; the stream then stays open for as long as the
  // container runs, and is closed at once where the container is said to have ended.
  const said = path.join(directory, 'container-log');
  if (fs.existsSync(said)) {
    process.stdout.write(fs.readFileSync(said, 'utf8'));
  }
  if (!fs.existsSync(path.join(directory, 'container-ended'))) {
    process.on('SIGTERM', () => process.exit(0));
    setInterval(() => undefined, 1 << 30);
  }
}
`;

export interface FakeDirectory {
  readonly directory: string;
  readonly ostrel: string;
  readonly docker: string;
  /** What the fake wrote to its record: one parsed JSON value per line. */
  record(file: string): unknown[];
  set(file: string, contents: string): void;
}

/** A directory holding a fake `ostrel` and a fake `docker`, and the files they record into. */
export function fakeDirectory(): FakeDirectory {
  const directory = mkdtempSync(join(tmpdir(), 'ostrel-testkit-fake-'));
  const ostrel = join(directory, 'ostrel');
  const docker = join(directory, 'docker');
  writeFileSync(ostrel, FAKE_OSTREL);
  writeFileSync(docker, FAKE_DOCKER);
  chmodSync(ostrel, 0o755);
  chmodSync(docker, 0o755);
  return {
    directory,
    ostrel,
    docker,
    record: (file) =>
      readFileSync(join(directory, file), 'utf8')
        .split('\n')
        .filter((line) => line !== '')
        .map((line) => JSON.parse(line) as unknown),
    set: (file, contents) => {
      writeFileSync(join(directory, file), contents);
    },
  };
}
