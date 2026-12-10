import http from 'node:http'
import { randomUUID } from 'node:crypto'
import { readFile, realpath, stat } from 'node:fs/promises'
import { resolve, sep, extname } from 'node:path'
import { fileURLToPath } from 'node:url'

const canonicalOrigin = 'https://lean4human.org'
const stagingHosts = new Set(['just-for-staging.lean4human.org', 'lean4human-lean4human-staging.apps.nyxid.ai'])
const allowedHosts = new Set(['lean4human.org', 'lean4human-lean4human.apps.nyxid.ai', ...stagingHosts])
const aliases = new Set(['www.lean4human.org', 'lean4human-lean4human.apps.nyxid.ai'])
const cacheControl = 'public, max-age=60'
const MAX_IN_FLIGHT = 32
const MAX_IMAGE_BYTES = 2 * 1024 * 1024
const MAX_JSON_BYTES = 256 * 1024
const mime = {
  '.html': 'text/html; charset=utf-8', '.md': 'text/markdown; charset=utf-8',
  '.txt': 'text/plain; charset=utf-8', '.svg': 'image/svg+xml',
  '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8',
  '.json': 'application/json', '.png': 'image/png', '.jpg': 'image/jpeg',
  '.webp': 'image/webp', '.ico': 'image/x-icon', '.woff2': 'font/woff2', '.woff': 'font/woff',
}
function hostName(host = '') {
  return host.toLowerCase().replace(/:\d+$/, '')
}
export function resolveApiOrigin(host, configured = process.env.API_UPSTREAM_URL) {
  if (configured) {
    try {
      const url = new URL(configured)
      if (['http:', 'https:'].includes(url.protocol) && !url.username && !url.password &&
          url.pathname === '/' && !url.search && !url.hash) return url.origin
    } catch { /* Use the explicit host allowlist below. */ }
  }
  const name = hostName(host)
  return allowedHosts.has(name) ? 'https://' + name : null
}
function validId(kind, id) {
  if (kind === 'contributors') return /^[1-9][0-9]{0,19}$/.exec(id)?.[0] === id && BigInt(id) <= 18446744073709551615n
  if (id.length > 100) return false
  const parts = /^L4H-(\d{4})(\d{2})(\d{2})-([01]\d|2[0-3])([0-5]\d)([0-5]\d)-[0-9A-F]{4}(?:[0-9A-F]{2}){0,6}-(?=[A-Za-z0-9-]*[A-Za-z])[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*$/.exec(id)
  if (!parts || parts[0] !== id || parts[1] === '0000') return false
  const iso = parts.slice(1, 4).join('-')
  const date = new Date(iso)
  return Number.isFinite(date.getTime()) && date.toISOString().startsWith(iso)
}
function escapeHtml(text) {
  return String(text).replace(/[\u0000-\u001F\u007F]/g, '').replace(/[&<>"']/g, char => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[char])
}
function literatureText(problem, locale) {
  const origin = problem.literature?.origin
  if (!origin && typeof problem.source === 'string' && problem.source.trim()) return problem.source.trim()
  const reference = problem.references?.[origin?.referenceIndex ?? 0]
  const proposers = Array.isArray(origin?.proposers) ? origin.proposers : []
  const names = locale === 'zh' ? proposers.join('、') : new Intl.ListFormat(locale).format(proposers)
  const { bylines } = copy[locale]
  let template = names ? bylines.proposer : ''
  if (Number.isInteger(origin?.year)) template = names ? bylines.proposal : bylines.proposalYear
  else if (Number.isInteger(origin?.sourceYear)) template = names ? bylines.proposerInSource : bylines.sourceYear
  const byline = template.replace(/\{(names|year)\}/g, (_, field) => field === 'names' ? names : String(origin.year ?? origin.sourceYear))
  const referenceText = [reference?.citation, reference?.locator].filter(part => part && !byline.includes(part)).join(' ')
  return [byline, referenceText].filter(Boolean).join(' — ')
}
const copy = {
  en: {
    proved: 'Proved', disproved: 'Disproved', unproved: 'Open Lean 4 target', attribution: 'Lean4Human first accepted solution',
    pending: 'Attribution pending', accepted: 'accepted first solutions', literature: 'Original literature',
    bylines: {
      proposer: 'Proposed by {names} (year unconfirmed)', proposal: 'Proposed by {names} in {year}',
      proposalYear: 'Proposed in {year} (proposer unconfirmed)', proposerInSource: 'Proposed by {names}, documented in the {year} source',
      sourceYear: 'Source published in {year}',
    },
    categories: {
      'formalized-proof': 'Original proof formalized', 'independent-proof': 'Independent proof', 'special-case': 'Special case verified',
      'open-resolution-proved': 'Previously open problem resolved · stated target proved',
      'open-resolution-disproved': 'Previously open problem resolved · stated target disproved',
    },
  },
  zh: {
    proved: '已证明', disproved: '已否证', unproved: '待证明矿脉', attribution: 'Lean4Human 本站首证归属',
    pending: '归属待确认', accepted: '采纳首解', literature: '原文献出处',
    bylines: {
      proposer: '{names} 提出，年份待考', proposal: '{names} 于 {year} 年提出', proposalYear: '{year} 年提出，提出者待考',
      proposerInSource: '{names} 提出，见于 {year} 年原文', sourceYear: '原文发表于 {year} 年',
    },
    categories: {
      'formalized-proof': '原证明已形式化', 'independent-proof': '独立证明', 'special-case': '特例已验证',
      'open-resolution-proved': '此前开放的问题获解 · 本题陈述获证',
      'open-resolution-disproved': '此前开放的问题获解 · 本题陈述被否证',
    },
  },
}
export function buildOgMetaTags(kind, id, locale, data, host) {
  const labels = copy[locale]
  if (!labels || !data || !validId(kind, id)) return null
  let title, description
  if (kind === 'problems') {
    if (data.problemId !== id || typeof data.title !== 'string' || !['proved', 'disproved', 'unproved'].includes(data.status)) return null
    title = data.title + ' · ' + labels[data.status]
    const literature = literatureText(data, locale)
    const login = data.inscription?.author?.login
    const proofSha = data.inscription?.proofSha
    const contribution = data.literature?.contribution
    const kind = contribution?.kind === 'open-resolution' ? contribution.kind + '-' + data.status : contribution?.kind
    const category = data.status !== 'unproved' && typeof proofSha === 'string' && proofSha.length > 0 &&
      proofSha === contribution?.proofSha && Object.hasOwn(labels.categories, kind) && labels.categories[kind]
    description = [labels[data.status], literature && labels.literature + ' · ' + literature,
      data.status !== 'unproved' && labels.attribution + ' · ' + (login ? '@' + login : labels.pending), category].filter(Boolean).join(' · ')
  } else if (kind === 'contributors') {
    if (data.githubId !== id || typeof data.login !== 'string' || !(data.summary?.acceptedSolutions > 0)) return null
    title = '@' + data.login
    description = data.summary.acceptedSolutions + ' ' + labels.accepted
  } else return null
  title += ' · Lean4Human'
  const name = hostName(host)
  const publicOrigin = stagingHosts.has(name) ? 'https://' + name : canonicalOrigin
  const url = publicOrigin + '/' + locale + '/' + kind + '/' + id
  const image = publicOrigin + '/og/' + kind + '/' + id + '.png?lang=' + locale
  const meta = (attribute, key, value) => '<meta ' + attribute + '="' + key + '" content="' + escapeHtml(value) + '" />'
  return [
    '<title>' + escapeHtml(title) + '</title>',
    meta('name', 'description', description), meta('property', 'og:type', 'website'),
    meta('property', 'og:site_name', 'Lean4Human'),
    meta('property', 'og:title', title), meta('property', 'og:description', description),
    meta('property', 'og:url', url), meta('property', 'og:image', image),
    meta('property', 'og:image:width', '1200'), meta('property', 'og:image:height', '630'),
    meta('property', 'og:image:alt', title),
    meta('name', 'twitter:card', 'summary_large_image'), meta('name', 'twitter:title', title),
    meta('name', 'twitter:description', description), meta('name', 'twitter:image', image),
  ].join('\n    ')
}
export function injectHeadMeta(html, tags) {
  if (!tags) return html
  return html.replace(/<head\b[^>]*>[\s\S]*?<\/head>/i, head => head
    .replace(/<title\b[^>]*>[\s\S]*?<\/title>/gi, '')
    .replace(/<meta\b[^>]*\b(?:name|property)\s*=\s*["'](?:description|og:[^"']+|twitter:[^"']+)["'][^>]*>/gi, '')
    .replace(/<\/head>/i, () => tags + '\n  </head>'))
}

function imageCache() {
  const maxEntries = 128, maxBytes = 24 * 1024 * 1024
  const values = new Map()
  let bytes = 0
  function remove(key) {
    const value = values.get(key)
    if (values.delete(key)) bytes -= value.body.length
  }
  return {
    get: key => values.get(key), remove,
    set(key, value) {
      remove(key)
      while (values.size >= maxEntries || bytes + value.body.length > maxBytes) remove(values.keys().next().value)
      values.set(key, value)
      bytes += value.body.length
    },
  }
}

function singleflight() {
  const pending = new Map()
  let inFlight = 0
  return async (key, timeout, load) => {
    if (pending.has(key)) return pending.get(key)
    if (inFlight >= MAX_IN_FLIGHT) throw new Error('upstream busy')
    const controller = new AbortController()
    let timer
    const deadline = new Promise((_, reject) => {
      timer = setTimeout(() => {
        controller.abort()
        reject(new Error('upstream timeout'))
      }, timeout)
    })
    inFlight += 1
    const work = Promise.resolve().then(() => load(controller.signal)).finally(() => { inFlight -= 1 })
    const task = Promise.race([work, deadline]).finally(() => {
      clearTimeout(timer)
      pending.delete(key)
    })
    pending.set(key, task)
    return task
  }
}
const pngSignature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10])
async function requestUpstream(fetcher, url, { signal, image = false, etag }) {
  const headers = etag ? { 'If-None-Match': etag } : undefined
  const response = await fetcher(url, { signal, redirect: 'error', headers })
  let consumed = false
  try {
    signal.throwIfAborted()
    const { status } = response
    if (status === 400 || status === 404 || (status === 304 && etag)) return { status }
    if (status !== 200) throw new Error('upstream unavailable')
    const limit = image ? MAX_IMAGE_BYTES : MAX_JSON_BYTES
    if (Number(response.headers.get('content-length')) > limit) throw new Error('upstream response too large')
    if (image && response.headers.get('content-type') !== 'image/png') throw new Error('invalid image')
    const chunks = []
    let size = 0
    const reader = response.body?.getReader()
    if (reader) {
      const abortRead = () => { void reader.cancel().catch(() => {}) }
      signal.addEventListener('abort', abortRead, { once: true })
      try {
        for (;;) {
          const { done, value } = await reader.read()
          signal.throwIfAborted()
          if (done) break
          size += value.byteLength
          if (size > limit) throw new Error('upstream response too large')
          chunks.push(value)
        }
      } finally {
        signal.removeEventListener('abort', abortRead)
        reader.releaseLock()
      }
    }
    consumed = true
    const body = Buffer.concat(chunks, size)
    if (!image) return { status, data: JSON.parse(body.toString('utf8')) }
    if (!body.subarray(0, pngSignature.length).equals(pngSignature)) throw new Error('invalid image')
    return { status, body, etag: response.headers.get('etag') }
  } finally {
    if (!consumed) await response.body?.cancel().catch(() => {})
    signal.throwIfAborted()
  }
}
function matchesEtag(header, etag) {
  return !!etag && typeof header === 'string' && header.split(',').some(tag => {
    const value = tag.trim()
    return value === '*' || value.replace(/^W\//, '') === etag
  })
}
export function createWebHandler({
  dist = fileURLToPath(new URL('./dist/', import.meta.url)),
  apiUpstream = process.env.API_UPSTREAM_URL, fetcher = fetch,
  clock = Date.now, log = event => console.log(JSON.stringify(event)),
} = {}) {
  const root = resolve(dist)
  const images = imageCache()
  const coalesce = singleflight()
  let realDistDir
  const staticPath = async file => {
    realDistDir ??= await realpath(root)
    return realpath(file).catch(() => null)
  }
  const withinDist = file => file.startsWith(realDistDir + sep)
  return async (req, res) => {
    const start = clock()
    const supplied = req.headers['x-request-id']
    const id = typeof supplied === 'string' && /^[A-Za-z0-9_-]{1,128}$/.test(supplied) ? supplied : randomUUID()
    res.setHeader('X-Request-Id', id)
    res.setHeader('X-Content-Type-Options', 'nosniff')
    const raw = req.url || '/'
    const path = raw.split('?')[0]
    let decoded
    try { decoded = decodeURIComponent(path) } catch { /* Reject malformed static paths below. */ }
    const privatePage = /^\/(?:(?:en|zh)\/)?(?:account|admin)(?:\/|$)/.test(decoded ?? path)
    if (privatePage) res.setHeader('Cache-Control', 'no-store')
    const health = path === '/healthz'
    const route = path === '/skill.md' || path.startsWith('/assets/') || path.startsWith('/og/') ? 'asset' : /^\/api(?:\/|$)/.test(path) ? 'api' : 'page'
    if (!health) res.once('finish', () => log({
      timestamp: new Date().toISOString(), level: res.statusCode >= 500 ? 'ERROR' : res.statusCode >= 400 ? 'WARN' : 'INFO',
      event: 'http_request', request_id: id,
      method: ['GET','HEAD','POST','PUT','DELETE','PATCH','OPTIONS'].includes(req.method) ? req.method : 'OTHER',
      route, status: String(res.statusCode), duration_s: Math.max(0, clock() - start) / 1000,
    }))
    const send = (status, type, body = '') => {
      res.statusCode = status
      if (type) res.setHeader('Content-Type', type)
      res.end(req.method === 'HEAD' ? undefined : body)
    }
    const error = (status, code) => send(status, 'application/json', JSON.stringify({ error: code }))
    try {
      if (!['GET', 'HEAD'].includes(req.method)) {
        res.setHeader('Allow', 'GET, HEAD')
        return send(405)
      }
      if (health) return send(200, 'text/plain', 'ok\n')
      if (aliases.has(hostName(req.headers.host))) {
        res.setHeader('Location', canonicalOrigin + (raw.startsWith('/') ? raw : '/'))
        return send(302)
      }
      if (/^\/api(?:\/|$)/.test(path)) return send(404)
      const origin = resolveApiOrigin(req.headers.host, apiUpstream)
      if (path.startsWith('/og/')) {
        const match = /^\/og\/(problems|contributors)\/([^/]+)\.png$/.exec(path)
        if (!match) return send(404)
        const [, kind, subject] = match
        if (!validId(kind, subject)) return error(400, kind === 'problems' ? 'invalid_problem_id' : 'invalid_contributor_id')
        const lang = new URLSearchParams(raw.split('?')[1]).get('lang') ?? 'en'
        if (!['en', 'zh'].includes(lang)) return error(400, 'invalid_locale')
        if (!origin) return error(503, 'og_unavailable')
        try {
          const url = origin + '/api/v1' + path + '?lang=' + lang
          const image = await coalesce(url, 2500, async signal => {
            const cached = images.get(url)
            const response = await requestUpstream(fetcher, url, { signal, image: true, etag: cached?.etag })
            if (response.status === 400 || response.status === 404) {
              images.remove(url)
              return response
            }
            const current = response.status === 304 ? cached : response
            images.set(url, current)
            return current
          })
          if (image.status !== 200) return error(image.status, image.status === 404 ? 'og_not_found' : 'og_bad_request')
          res.setHeader('Cache-Control', cacheControl)
          if (image.etag) res.setHeader('ETag', image.etag)
          return matchesEtag(req.headers['if-none-match'], image.etag) ? send(304) : send(200, 'image/png', image.body)
        } catch { return error(503, 'og_unavailable') }
      }
      if (!decoded?.startsWith('/') || decoded.includes('\\') || decoded.includes('\0') || decoded.split('/').some(part => part === '..' || part === '.')) return send(404)
      const file = resolve(root, '.' + decoded)
      if (file !== root && !file.startsWith(root + sep)) return send(404)
      if (!privatePage && file !== root) {
        const target = await staticPath(file)
        if (target && !withinDist(target)) return send(404)
        const info = target && await stat(target).catch(() => null)
        if (info?.isFile()) {
          if (path === '/skill.md') res.setHeader('Cache-Control', 'public, max-age=300')
          else if (path.startsWith('/assets/')) res.setHeader('Cache-Control', 'public, max-age=31536000, immutable')
          return send(200, mime[extname(file)] ?? 'application/octet-stream', await readFile(target))
        }
      }
      if (path.startsWith('/assets/') || path === '/skill.md') return send(404)
      const index = await staticPath(resolve(root, 'index.html'))
      if (!index || !withinDist(index)) return send(404)
      const html = await readFile(index, 'utf8')
      const page = /^\/(en|zh)\/(problems|contributors)\/([^/]+)$/.exec(path)
      if (origin && page && validId(page[2], page[3])) {
        const [, locale, kind, subject] = page
        const url = origin + '/api/v1/' + kind + '/' + subject + '?locale=' + locale
        try {
          const result = await coalesce(url, 800, signal => requestUpstream(fetcher, url, { signal }))
          if (result.status === 200) return send(200, mime['.html'], injectHeadMeta(html, buildOgMetaTags(kind, subject, locale, result.data, req.headers.host)))
        } catch { /* Keep the SPA usable during upstream failures. */ }
      }
      return send(200, mime['.html'], html)
    } catch {
      return send(500, 'text/plain', 'Web service unavailable\n')
    }
  }
}

export function registerShutdown(server, signals = process) {
  let deadline
  function shutdown() {
    if (deadline) return
    deadline = setTimeout(() => signals.exit(1), 10_000)
    deadline.unref()
    server.close(error => {
      clearTimeout(deadline)
      signals.exit(error ? 1 : 0)
    })
  }
  signals.on('SIGTERM', shutdown)
  signals.on('SIGINT', shutdown)
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const server = http.createServer(createWebHandler())
  registerShutdown(server)
  server.listen(Number(process.env.PORT || 8080), '0.0.0.0')
}
