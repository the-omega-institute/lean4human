import { readFileSync } from 'node:fs';

const bytes = readFileSync(new URL('./policy.wasm', import.meta.url));
export const policy = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;

// The policy receives the full integer range supported by the JSON adapter.
export const integer = value => Number.isSafeInteger(value) ? BigInt(value) : -1n;

export function appIdentity(view, options) {
  return policy.identity(view?.name === options.app, view?.project === options.project,
    view?.owner_type === (options.org ? 'org' : 'person'), Boolean(view?.owner),
    Boolean(options.org), view?.owner === options.org, integer(view?.generation));
}
