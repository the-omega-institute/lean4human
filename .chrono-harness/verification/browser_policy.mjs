import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import * as policies from '../../web/src/browserPolicy.ts'

const seen = new Map(Object.keys(policies).map(name => [name, new Set()]))
for (const row of readFileSync(process.argv[2], 'utf8').trimEnd().split('\n')) {
  const match = /^(\w+) (0|[1-9]\d*) (\w+)$/.exec(row)
  assert.ok(match, row)
  const [, name, index, expected] = match
  const fn = policies[name]
  assert.equal(typeof fn, 'function', name)
  const mask = Number(index)
  assert.ok(mask < 2 ** fn.length && !seen.get(name).has(mask), row)
  seen.get(name).add(mask)
  const args = Array.from({ length: fn.length }, (_, i) => Boolean(mask & (2 ** i)))
  const verdict = expected === 'true' ? true : expected === 'false' ? false : expected.toLowerCase()
  assert.equal(fn(...args), verdict, row)
}
let cases = 0
for (const [name, masks] of seen) {
  assert.equal(masks.size, 2 ** policies[name].length, name + ' incomplete')
  cases += masks.size
}
console.log('Matched %d normalized input combinations across %d browser decisions', cases, seen.size)
