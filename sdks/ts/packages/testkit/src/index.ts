import { SDK_NAME } from '@naharoo/ostrel-sdk';

/** The name the SDK under test sends to the node. */
export function sdkName(): string {
  return SDK_NAME;
}
