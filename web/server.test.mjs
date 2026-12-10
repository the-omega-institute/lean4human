import assert from 'node:assert/strict'
import { EventEmitter, once } from 'node:events'
import { mkdtemp, mkdir, readFile, writeFile, rm, symlink } from 'node:fs/promises'
import http from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { buildOgMetaTags, createWebHandler, injectHeadMeta, registerShutdown, resolveApiOrigin } from './server.mjs'

const id = 'L4H-20261210-123456-ABCD-example'
const png = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3])
const html = await readFile(new URL('./index.html', import.meta.url), 'utf8')
const problem = { problemId: id, title: 'A & B < C "quoted"', status: 'proved',
  references: [{ citation: 'Other' }, { citation: 'Preferred citation', locator: 'p. 4' }],
  literature: { origin: { proposers: ['Author'], year: 2020, referenceIndex: 1 } },
  inscription: { author: { login: 'mathematician' } } }
const contributor = { githubId: '42', login: 'mathematician', summary: { acceptedSolutions: 2 } }

async function fixture(t, options = {}) {
  const parent = await mkdtemp(join(tmpdir(), 'lean4human-og-'))
  const dir = join(parent, 'dist')
  t.after(() => rm(parent, { recursive: true, force: true }))
  await mkdir(join(dir, 'assets'), { recursive: true })
  await writeFile(join(dir, 'index.html'), html)
  await writeFile(join(dir, 'assets', 'app.js'), 'app')
  await writeFile(join(dir, 'favicon.svg'), '<svg/>')
  const calls = [], logs = []
  const fetcher = async (url, init) => {
    calls.push(url)
    assert.equal(init.redirect, 'error')
    if (options.fetcher) return options.fetcher(url, init)
    return url.includes('/og/')
      ? new Response(png, { headers: { 'content-type': 'image/png', etag: '"abc"' } })
      : Response.json(url.includes('/contributors/') ? contributor : problem)
  }
  const handler = createWebHandler({ dist: dir, apiUpstream: '', fetcher, log: event => logs.push(event), ...options, fetcher })
  async function request(url, headers = {}, method = 'GET') {
    const res = new EventEmitter()
    res.headers = {}
    res.setHeader = (key, value) => { res.headers[key.toLowerCase()] = value }
    res.end = body => { res.body = body; res.emit('finish') }
    await handler({ method, url, headers: { host: 'lean4human.org', ...headers } }, res)
    assert.ok(res.headers['x-request-id'])
    return res
  }
  return { request, calls, logs, dir, parent }
}

test('preserves static and alias contracts and categorical access logs', async t => {
  const { request, calls, logs } = await fixture(t)
  const health = await request('/healthz')
  assert.equal(health.body, 'ok\n')
  assert.equal(health.headers['content-type'], 'text/plain')
  assert.equal(logs.length, 0)
  const asset = await request('/assets/app.js?private=value', { cookie: 'private', 'x-request-id': 'test-id' })
  assert.equal(asset.statusCode, 200)
  assert.equal(asset.headers['x-request-id'], 'test-id')
  assert.equal(logs[0].route, 'asset')
  assert.ok(!JSON.stringify(logs).includes('private'))
  for (const host of ['www.lean4human.org', 'lean4human-lean4human.apps.nyxid.ai']) {
    for (const path of ['/favicon.svg', '/og/contributors/42.png', '/zh/account', '/account']) {
      const result = await request(path, { host })
      assert.equal(result.statusCode, 302)
      assert.equal(result.headers.location, 'https://lean4human.org' + path)
      if (path.endsWith('/account')) assert.equal(result.headers['cache-control'], 'no-store')
    }
  }
  for (const path of ['/api', '/api/v1/problems', '/assets/missing.js', '/assets/../index.html']) {
    assert.equal((await request(path)).statusCode, 404)
  }
  assert.equal((await request('/assets/app.js')).headers['cache-control'], 'public, max-age=31536000, immutable')
  assert.equal((await request('/favicon.svg')).headers['content-type'], 'image/svg+xml')
  assert.equal(calls.length, 0)
})

function imageResponse(body = png, etag = '"abc"') {
  return new Response(body, { headers: { 'content-type': 'image/png', etag } })
}

test('public PNG proxy revalidates cached bytes before answering client ETags', async t => {
  let currentBody = png, currentEtag = '"abc"'
  const validators = []
  const { request, calls } = await fixture(t, { fetcher: (url, init) => {
    assert.equal(new Headers(init.headers).get('cache-control'), 'no-cache')
    const validator = init.headers?.['If-None-Match']
    validators.push(validator)
    return validator === currentEtag ? new Response(null, { status: 304 }) : imageResponse(currentBody, currentEtag)
  } })
  const path = '/og/problems/' + id + '.png?lang=zh'
  const results = [await request(path)]
  for (const result of results) {
    assert.equal(result.statusCode, 200)
    assert.deepEqual(result.body, png)
    assert.equal(result.headers['content-type'], 'image/png')
    assert.equal(result.headers['cache-control'], 'public, max-age=60')
    assert.equal(result.headers['x-content-type-options'], 'nosniff')
  }
  assert.equal(calls.length, 1)
  assert.equal(calls[0], 'https://lean4human.org/api/v1' + path)
  assert.equal((await request(path, { 'if-none-match': 'W/"abc"' })).statusCode, 304)
  assert.deepEqual((await request(path)).body, png)
  currentEtag = '"def"'
  currentBody = Buffer.concat([png, Buffer.from([4])])
  const fresh = await request(path, { 'if-none-match': '"abc"' })
  assert.equal(fresh.statusCode, 200)
  assert.equal(fresh.headers.etag, '"def"')
  assert.deepEqual(fresh.body, currentBody)
  const head = await request(path, {}, 'HEAD')
  assert.equal(head.statusCode, 200)
  assert.equal(head.body, undefined)
  assert.deepEqual(validators, [undefined, '"abc"', '"abc"', '"abc"', '"def"'])
  assert.equal((await request('/og/contributors/42.png')).statusCode, 200)
  for (const path of ['/og/problems/invalid.png', '/og/contributors/0.png', '/og/contributors/042.png']) {
    assert.equal((await request(path)).statusCode, 400)
  }
  assert.equal(calls.length, 6)
})

test('PNG proxy cancels error responses and emits safe errors', async t => {
  let status = 404
  const cancelled = []
  const { request } = await fixture(t, { fetcher: () => new Response(new ReadableStream({
    start(controller) { controller.enqueue(Buffer.from('<html>upstream error</html>')) },
    cancel() { cancelled.push(status) },
  }), { status, headers: { 'content-type': 'text/html' } }) })
  for (const expected of [404, 400, 503]) {
    status = expected
    const result = await request('/og/contributors/42.png')
    assert.equal(result.statusCode, expected)
    assert.equal(result.headers['content-type'], 'application/json')
    assert.equal(result.headers['x-content-type-options'], 'nosniff')
    assert.ok(!result.body.includes('upstream'))
  }
  assert.deepEqual(cancelled, [404, 400, 503])
})

test('withdrawals are visible on the first request after warming both PNG and HTML', async t => {
  let withdrawn = false
  const validators = []
  const { request } = await fixture(t, { fetcher: (url, init) => {
    assert.equal(new Headers(init.headers).get('cache-control'), 'no-cache')
    if (url.includes('/og/')) validators.push(init.headers?.['If-None-Match'])
    if (withdrawn) return Response.json({}, { status: 404 })
    if (url.includes('/og/')) return imageResponse()
    return Response.json(url.includes('/contributors/') ? contributor : problem)
  } })
  for (const subject of ['problems/' + id, 'contributors/42']) {
    const image = '/og/' + subject + '.png', page = '/en/' + subject
    const warm = await request(image)
    assert.equal(warm.statusCode, 200)
    assert.equal(warm.headers.etag, '"abc"')
    assert.notEqual((await request(page)).body, html)
    withdrawn = true
    assert.equal((await request(image, { 'if-none-match': warm.headers.etag })).statusCode, 404)
    assert.equal((await request(image)).statusCode, 404)
    assert.equal((await request(page)).body, html)
    withdrawn = false
  }
  assert.deepEqual(validators, [undefined, '"abc"', undefined, undefined, '"abc"', undefined])
})

for (const kind of ['PNG', 'HTML']) {
  test(`${kind} independently checks a withdrawal while an older public response is paused`, async t => {
    const image = kind === 'PNG'
    const path = (image ? '/og/problems/' : '/en/problems/') + id + (image ? '.png' : '')
    const headers = image ? { 'if-none-match': '"abc"' } : {}
    const started = Promise.withResolvers()
    const release = Promise.withResolvers()
    const rechecked = Promise.withResolvers()
    let state = 'public'
    const { request } = await fixture(t, { fetcher: async (url, init) => {
      if (state === 'withdrawn') {
        rechecked.resolve(true)
        return new Response(null, { status: 404 })
      }
      if (state === 'paused') {
        if (image) assert.equal(init.headers?.['If-None-Match'], '"abc"')
        const publicResponse = image ? new Response(null, { status: 304 }) : Response.json(problem)
        started.resolve()
        await release.promise
        return publicResponse
      }
      return image ? imageResponse() : Response.json(problem)
    } })
    const warm = await request(path)
    assert.equal(warm.statusCode, 200)
    if (image) assert.equal(warm.headers.etag, '"abc"')
    else assert.notEqual(warm.body, html)
    state = 'paused'
    const before = request(path, headers)
    try {
      await started.promise
      state = 'withdrawn'
      const during = request(path, headers)
      assert.equal(await Promise.race([rechecked.promise, during]), true, 'B must start a fresh probe')
      const after = await during
      assert.equal(after.statusCode, image ? 404 : 200)
      if (!image) assert.equal(after.body, html)
    } finally {
      release.resolve()
      const old = await before
      assert.equal(old.statusCode, image ? 304 : 200)
      if (!image) assert.notEqual(old.body, html)
    }
  })
}

test('HTML preserves a locator matching the proposal year and escapes C1 controls', () => {
  const tags = buildOgMetaTags('problems', id, 'en', {
    ...problem, title: 'Before\u0085After',
    references: [{ citation: 'Collected works', locator: '1900' }],
    literature: { origin: { proposers: ['Author'], year: 1900, referenceIndex: 0 } },
  })
  assert.match(tags, /BeforeAfter/)
  assert.ok(!tags.includes('\u0085'))
  assert.match(tags, /Proposed by Author in 1900 — Collected works 1900/)
})

test('HTML metadata comes from public fields and leaves SPA resources intact', async t => {
  const { request, calls } = await fixture(t)
  const result = await request('/en/problems/' + id)
  assert.equal(calls.length, 1)
  const body = result.body
  assert.match(body, /A &amp; B &lt; C &quot;quoted&quot;/)
  assert.match(body, /Preferred citation p\. 4/)
  assert.match(body, /@mathematician/)
  assert.match(body, /twitter:card" content="summary_large_image/)
  assert.ok(body.includes('https://lean4human.org/og/problems/' + id + '.png?lang=en'))
  assert.equal((body.match(/<title>/g) ?? []).length, 1)
  assert.ok(body.includes('<div id="root"></div>'))
  assert.ok(body.includes('<script type="module" src="/src/main.tsx"></script>'))
  const profile = (await request('/zh/contributors/42')).body
  assert.match(profile, /2 采纳首解/)
  assert.ok(profile.includes('/og/contributors/42.png?lang=zh'))
  const open = injectHeadMeta(html, buildOgMetaTags('problems', id, 'zh', { ...problem, status: 'unproved' }))
  assert.match(open, /待证明矿脉/)
  assert.ok(!open.includes('@mathematician'))
  assert.ok(!open.includes('Other'))
})

test('missing and timed-out pages fall back and private routes never fetch', async t => {
  const { request, calls } = await fixture(t, { fetcher: (url, { signal }) => {
    if (url.includes('/contributors/')) {
      return new Promise((_, reject) => signal.addEventListener('abort', () => reject(signal.reason), { once: true }))
    }
    return Response.json({}, { status: 404 })
  } })
  assert.equal((await request('/en/problems/' + id)).body, html)
  const start = performance.now()
  assert.equal((await request('/en/contributors/42')).body, html)
  assert.ok(performance.now() - start < 1500)
  for (const path of ['/zh/account', '/en/admin/settings', '/account', '/admin/settings', '/zh/%61ccount']) {
    const result = await request(path)
    assert.equal(result.body, html)
    assert.equal(result.headers['cache-control'], 'no-store')
    const rejected = await request(path, {}, 'POST')
    assert.equal(rejected.statusCode, 405)
    assert.equal(rejected.headers['cache-control'], 'no-store')
    assert.equal(rejected.headers.allow, 'GET, HEAD')
  }
  assert.equal((await request('/account', { host: 'www.lean4human.org' }, 'POST')).headers['cache-control'], 'no-store')
  assert.equal((await request('/en/problems/' + id + '/contribute')).body, html)
  assert.equal(calls.length, 2)
  assert.equal((await request('/en/problems/' + id, { host: 'unknown.example' })).body, html)
  assert.equal((await request('/og/contributors/42.png', { host: 'unknown.example' })).statusCode, 503)
  assert.equal(calls.length, 2)
})

test('real paths cannot serve files outside the distribution root', async t => {
  const { request, dir, parent } = await fixture(t)
  const secret = join(parent, 'secret.txt')
  await writeFile(secret, 'outside dist')
  await symlink(secret, join(dir, 'assets', 'outside.txt'))
  await symlink(secret, join(dir, 'outside.txt'))
  await symlink(join(dir, 'assets', 'app.js'), join(dir, 'assets', 'inside.js'))
  assert.equal((await request('/assets/outside.txt')).statusCode, 404)
  assert.equal((await request('/outside.txt')).statusCode, 404)
  assert.equal((await request('/assets/inside.js')).body.toString(), 'app')
  await rm(join(dir, 'index.html'))
  await symlink(secret, join(dir, 'index.html'))
  assert.equal((await request('/')).statusCode, 404)
})

test('metadata uses staging request hosts and verified literary attribution, with control characters stripped', async t => {
  const proofSha = 'a'.repeat(40)
  const record = {
    ...problem, title: 'A\u0000B\u000AC\u001FD\u007F',
    literature: {
      origin: { proposers: ['Hilbert'], sourceYear: 1900 },
      contribution: { kind: 'formalized-proof', proofSha },
    },
    references: [{ citation: 'Hilbert', locator: 'Problem 10' }],
    inscription: { ...problem.inscription, proofSha },
  }
  const { request } = await fixture(t, { apiUpstream: 'http://127.0.0.1:3001', fetcher: () => Response.json(record) })
  for (const host of ['just-for-staging.lean4human.org', 'lean4human-lean4human-staging.apps.nyxid.ai']) {
    const { body } = await request('/en/problems/' + id, { host })
    assert.match(body, /<title>ABCD · Proved · Lean4Human<\/title>/)
    assert.match(body, /Proposed by Hilbert, documented in the 1900 source — Problem 10/)
    assert.match(body, /<meta name="description"[^>]+Original proof formalized/)
    assert.ok(body.includes('https://' + host + '/en/problems/' + id))
    assert.ok(body.includes('https://' + host + '/og/problems/' + id + '.png?lang=en'))
  }
  const mismatch = buildOgMetaTags('problems', id, 'zh', {
    ...record, literature: { ...record.literature, origin: { year: 1899, sourceYear: 1900, proposers: [] } },
    inscription: { ...record.inscription, proofSha: 'b'.repeat(40) },
  })
  assert.match(mismatch, /1899 年提出，提出者待考/)
  assert.doesNotMatch(mismatch, /1900 年原文|原证明已形式化/)
  const sourceOnly = buildOgMetaTags('problems', id, 'zh', {
    ...record, literature: { origin: { sourceYear: 1900, proposers: [] } },
  })
  assert.match(sourceOnly, /原文发表于 1900 年/)
})

test('upstream concurrency is shared by PNG and HTML requests and releases capacity on completion', async t => {
  const hold = Promise.withResolvers()
  const { request, calls } = await fixture(t, { fetcher: async () => {
    await hold.promise
    return imageResponse()
  } })
  const active = Array.from({ length: 32 }, (_, index) => request('/og/contributors/' + (index + 1) + '.png'))
  try {
    assert.equal((await request('/og/contributors/1.png')).statusCode, 503)
    assert.equal((await request('/og/contributors/33.png')).statusCode, 503)
    assert.equal((await request('/en/problems/' + id)).body, html)
    assert.equal(calls.length, 32)
  } finally {
    hold.resolve()
    assert.ok((await Promise.all(active)).every(result => result.statusCode === 200))
  }
  assert.equal((await request('/og/contributors/33.png')).statusCode, 200)
})

test('oversized and timed-out upstream bodies are cancelled', async t => {
  const cancelled = []
  let stalled = false
  const { request } = await fixture(t, { fetcher: url => {
    const image = url.includes('/og/')
    const body = new ReadableStream({
      start(controller) {
        if (!stalled) controller.enqueue(new Uint8Array((image ? 2 * 1024 * 1024 : 256 * 1024) + 1))
      },
      cancel() { cancelled.push(stalled ? 'timeout' : image ? 'image' : 'json') },
    })
    return new Response(body, { headers: { 'content-type': image ? 'image/png' : 'application/json' } })
  } })
  assert.equal((await request('/og/contributors/42.png')).statusCode, 503)
  assert.equal((await request('/en/problems/' + id)).body, html)
  stalled = true
  assert.equal((await request('/en/problems/' + id)).body, html)
  assert.deepEqual(cancelled, ['image', 'json', 'timeout'])
})

test('SIGTERM drains an admitted request and prevents new connections', async () => {
  const admitted = Promise.withResolvers(), release = Promise.withResolvers(), exited = Promise.withResolvers()
  const server = http.createServer(async (_req, res) => {
    admitted.resolve()
    await release.promise
    res.end('drained')
  })
  const signals = new EventEmitter()
  signals.exit = exited.resolve
  registerShutdown(server, signals)
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const url = 'http://127.0.0.1:' + server.address().port
  const response = fetch(url, { headers: { connection: 'close' } })
  try {
    await admitted.promise
    signals.emit('SIGTERM')
    assert.equal(server.listening, false)
    signals.emit('SIGINT')
  } finally {
    release.resolve()
  }
  assert.equal(await (await response).text(), 'drained')
  assert.equal(await exited.promise, 0)
})

test('only configured HTTP origins or exact allowlisted hosts resolve', () => {
  assert.equal(resolveApiOrigin('LEAN4HUMAN.ORG:8080', ''), 'https://lean4human.org')
  assert.equal(resolveApiOrigin('unknown.example', 'http://127.0.0.1:3001'), 'http://127.0.0.1:3001')
  assert.equal(resolveApiOrigin('unknown.example', 'file:///tmp/example'), null)
  assert.equal(resolveApiOrigin('unknown.example', ''), null)
})
