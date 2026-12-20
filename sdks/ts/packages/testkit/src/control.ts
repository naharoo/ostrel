/** What a contract needs to be pushed: its package and the descriptor set that holds it, as bytes or as base64. */
export interface Contract {
  readonly package: string;
  readonly descriptorSet: Uint8Array | string;
}

/** The node refused a contract. */
export class ContractRefused extends Error {
  override readonly name = 'ContractRefused';

  constructor(
    readonly contract: string,
    readonly status: number,
    readonly body: string,
  ) {
    super(`the node refused the contract \`${contract}\` with status ${String(status)}: ${body}`);
  }
}

/** Pushes the contract through the control port of a dev node, which takes any token as an admin's. */
export async function pushContract(controlUrl: string, contract: Contract): Promise<void> {
  const descriptorSet =
    typeof contract.descriptorSet === 'string'
      ? contract.descriptorSet
      : Buffer.from(contract.descriptorSet).toString('base64');
  const answer = await fetch(`${controlUrl}/api/v1/contracts:push`, {
    method: 'POST',
    headers: { 'content-type': 'application/json', authorization: 'Bearer dev' },
    body: JSON.stringify({
      package: contract.package,
      descriptor_set: descriptorSet,
      force: false,
    }),
  });
  if (answer.status !== 200) {
    throw new ContractRefused(contract.package, answer.status, await answer.text());
  }
}
