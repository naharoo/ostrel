// The module customization hooks of ts_probe.mjs: they run beside the program and write down each resolution and
// each load, as they happen, one JSON line each.
import { appendFileSync } from 'node:fs';

let file;

export function initialize(data) {
  file = data.file;
}

export async function resolve(specifier, context, next) {
  const resolved = await next(specifier, context);
  appendFileSync(file, `${JSON.stringify({ resolved: { specifier, url: resolved.url } })}\n`);
  return resolved;
}

export async function load(url, context, next) {
  appendFileSync(file, `${JSON.stringify({ loaded: url })}\n`);
  return next(url, context);
}
