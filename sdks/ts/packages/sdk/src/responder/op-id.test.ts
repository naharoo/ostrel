import { describe, expect, it } from 'vitest';

import { OpIdError, parseOpId } from './op-id.js';

const NO_MAJOR = (found: string): string =>
  `OpId package is invalid: contract package must end with a major version segment such as \`v1\` or \`v2beta1\`, found \`${found}\``;

describe('an op id', () => {
  it('is split into its contract, service and method', () => {
    expect(parseOpId('acme.orders.v2beta1.Orders/Create')).toEqual({
      contract: 'acme.orders.v2beta1',
      service: 'Orders',
      method: 'Create',
    });
  });

  it.each([
    ['', 'OpId is empty'],
    ['acme.v1.Orders', 'OpId must separate the service from the method with `/`'],
    ['acme.v1.Orders/', 'OpId has no method after `/`'],
    ['Orders/Create', 'OpId has no package before the service'],
    ['.Orders/Create', 'OpId has no package before the service'],
    ['acme.v1./Create', 'OpId has no service before `/`'],
    ['acme.v1.1Orders/Create', 'OpId service `1Orders` is not a protobuf identifier'],
    ['acme.v1.Orders/Cre-ate', 'OpId method `Cre-ate` is not a protobuf identifier'],
    [
      'acme..v1.Orders/Create',
      'OpId package is invalid: contract package segment `` is not a protobuf identifier',
    ],
    ['acme.orders.Orders/Create', NO_MAJOR('orders')],
    ['acme.v0.Orders/Create', NO_MAJOR('v0')],
    ['acme.v1alpha0.Orders/Create', NO_MAJOR('v1alpha0')],
    ['acme.v01.Orders/Create', NO_MAJOR('v01')],
  ])('is refused when it is %j', (text, why) => {
    expect(() => parseOpId(text)).toThrow(new OpIdError(why));
  });
});
