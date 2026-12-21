import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

import { describe, expect, it } from 'vitest';

import { InvokeClientFrameSchema } from './gen/ostrel/gateway/v1/gateway_pb.js';

const here = new URL('.', import.meta.url);

describe('the generated wire messages', () => {
  it('come from the gateway proto as it is now; run scripts/generate-wire.sh when this fails', () => {
    const proto = readFileSync(
      new URL('../../../../../../proto/ostrel/gateway/v1/gateway.proto', here),
    );
    const generatedFrom = readFileSync(new URL('gen/PROTO_SHA256', here), 'utf8').trim();
    expect(createHash('sha256').update(proto).digest('hex')).toBe(generatedFrom);
  });

  it('name the Invoke frame of the gateway protocol', () => {
    expect(InvokeClientFrameSchema.typeName).toBe('ostrel.gateway.v1.InvokeClientFrame');
  });
});
