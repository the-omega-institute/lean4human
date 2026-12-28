import assert from 'node:assert/strict'
import test, { type TestContext } from 'node:test'
import { dirname } from 'node:path'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'
import { dayPosition, growthAreaPath, growthPath, growthScale, overlapsEarlierTrend, trendChange } from './catalogGrowthModel.ts'
import { mathRenderSource } from './mathSource.ts'
import {
  attributionCorrectionHref, browseProblems, chartedWorkList, citedDeclarations, readCatalogOverview, readSolutionPaper, watchCatalogOverview, type CatalogOverviewState,
} from './problems.ts'

const doi = '10.5281/zenodo.42'
const conceptDoi = '10.5281/zenodo.40'
const recordOrigin = 'https://zenodo.org'
const testRecord = { doi: '10.5072/zenodo.670130', recordOrigin: 'https://sandbox.zenodo.org' }
const testConcept = '10.5072/zenodo.670129'
const bibliography = {
  title: 'Exact A & B', publishedOn: '2026-12-26T23:59:00Z', version: 3,
  authors: [
    { name: 'A. Writer', kind: 'personal', orcid: '0000-0002-1825-0097', affiliation: 'Research Lab' },
    { name: 'Example Group', kind: 'organization' },
  ],
}

test('only the registered GitHub repository and exact paper release can supply the PDF', async () => {
  const problemId = 'L4H-20261213-113405-5C7C-AdditiveDisplacementForSignedIntervals'
  const path = '/api/v1/problems/' + problemId + '/solution-paper'
  const commit = 'a'.repeat(40)
  const targetDigest = '1'.repeat(64)
  const signal = new AbortController().signal
  for (const owner of ['lean4human', 'lean4human-staging']) {
    const repository = owner + '/' + problemId
    const repo = 'https://github.com/' + repository
    const tag = 'solution-paper-' + commit
    const pdfUrl = repo + '/releases/download/' + tag + '/paper.pdf'
    const edition = { repository, commit, tag, targetDigest, pdfUrl, pdfSha256: '2'.repeat(64) }
    const read = (changes = {}, status = 200) => readSolutionPaper(problemId, repo, targetDigest, signal,
      async (url, init) => {
        assert.equal(url, path + '?linksOnly=true&view=public')
        assert.equal(init?.signal, signal)
        return Response.json({ ...edition, ...changes }, { status })
      })
    assert.deepEqual(await read({ sourceUrl: 'unused', doi: '10.5072/zenodo.123' }), { pdfUrl })
    const published = { doi, conceptDoi, recordOrigin, bibliography }
    if (owner === 'lean4human') {
      for (const reviewStatus of ['pending', 'claimed', 'approved', 'returned', 'needs_evidence', 'rejected', 'uncertain']) {
        assert.deepEqual(await read({ ...published, reviewStatus, privateReason: 'secret' }), { pdfUrl, reviewStatus })
      }
      assert.deepEqual(await read({ ...published, reviewStatus: 'future' }), { pdfUrl, reviewStatus: 'uncertain' })
      assert.deepEqual(await read({ ...published, reviewStatus: 'verified' }), { pdfUrl, reviewStatus: 'verified', ...published })
      assert.deepEqual(await read(published), { pdfUrl, ...published })
      assert.deepEqual(await read({ doi, recordOrigin }), { pdfUrl, doi, recordOrigin })
      assert.deepEqual(await read(testRecord), { pdfUrl })
      for (const mismatch of [
        { doi: null }, { doi: doi + '?query' }, { doi: '10.5072/zenodo.42' },
        { recordOrigin: 'https://sandbox.zenodo.org' }, { recordOrigin: null },
      ]) assert.deepEqual(await read({ ...published, ...mismatch }), { pdfUrl })
      for (const invalid of [
        { title: ' ' }, { publishedOn: '2026-02-31T00:00:00Z' }, { authors: [] },
        { version: 0 }, { authors: [...bibliography.authors, { kind: 'personal' }] },
      ]) assert.deepEqual(await read({ ...published, bibliography: { ...bibliography, ...invalid } }), { pdfUrl, doi, conceptDoi, recordOrigin })
      const name = 'A. Writer'
      const kind = 'personal'
      for (const orcid of ['javascript:alert(1)', '0000-0002-1825-0098']) {
        const data = await read({ ...published, bibliography: { ...bibliography, authors: [{ name, kind, orcid, privateId: 1 }] } })
        assert.deepEqual(data?.bibliography?.authors, [{ name, kind }])
      }
    } else {
      assert.deepEqual(await read(published), { pdfUrl })
      const archived = { ...testRecord, conceptDoi: testConcept, bibliography }
      assert.deepEqual(await read(archived), { pdfUrl, ...archived })
      assert.deepEqual(await read({ ...archived, conceptDoi }), { pdfUrl, ...testRecord, bibliography })
      for (const mismatch of [{ doi }, { recordOrigin }, { recordOrigin: testRecord.recordOrigin + '.invalid' }]) {
        assert.deepEqual(await read({ ...archived, ...mismatch }), { pdfUrl })
      }
    }
    for (const changes of [
      { repository: 'other/' + problemId }, { targetDigest: edition.pdfSha256 }, { tag: 'latest' },
      { commit: 'a'.repeat(39) }, { pdfSha256: 'xyz' },
      { pdfUrl: path + '/' + commit + '/paper.pdf' }, { pdfUrl: 'https://example.org/paper.pdf' },
      { pdfUrl: pdfUrl.replace(owner, 'other') }, { pdfUrl: pdfUrl.replace(commit, 'c'.repeat(40)) },
      { pdfUrl: pdfUrl.replace(tag, 'latest') }, { pdfUrl: pdfUrl.replace('paper.pdf', 'source.zip') },
      { pdfUrl: pdfUrl + '?redirect' }, { pdfUrl: [pdfUrl] },
    ]) assert.equal(await read(changes), null, JSON.stringify(changes))
    assert.equal(await read({}, 404), null)
    await assert.rejects(read({}, 503), { status: 503 })
  }
})

test('catalog paper badges need no detail requests and malformed optional fields never break results', async t => {
  const entries = [{ doi, recordOrigin }, {}, { doi: 'javascript:alert(1)' }, null, [], undefined,
    testRecord, { ...testRecord, recordOrigin }, { ...testRecord, doi: testRecord.doi + '?x' }]
  const fetchPage = t.mock.fn(async () => Response.json({
    // An accepted receipt can precede the separate public verdict.
    problems: entries.map((solutionPaper, i) => ({ status: i === 0 ? 'unproved' : 'proved', tags: [], title: String(i), solutionPaper })),
  }))
  const page = await browseProblems('zh', { tags: [], q: '' }, new AbortController().signal, fetchPage)
  assert.deepEqual(page.problems.map(problem => problem.solutionPaper),
    [{ doi, recordOrigin }, {}, {}, undefined, undefined, undefined, testRecord, {}, {}])
  assert.equal(fetchPage.mock.callCount(), 1)
})

test('a new preprint cannot reuse the previous edition’s archive or imply a journal review', async t => {
  const { SolutionPaperRecord } = await problemRenderer(t)
  const pending = { doi, recordOrigin, reviewStatus: 'approved' }
  const page = await browseProblems('zh', { tags: [], q: '' }, new AbortController().signal, async () =>
    Response.json({ problems: [{ status: 'proved', tags: [], title: 'Q', solutionPaper: pending }] }))
  assert.deepEqual(page.problems[0].solutionPaper, {})
  const pdfUrl = 'https://github.com/lean4human/q/releases/download/solution-paper-' + 'a'.repeat(40) + '/paper.pdf'
  for (const locale of ['zh', 'en']) {
    const markup = renderToStaticMarkup(createElement(SolutionPaperRecord, {
      locale, paper: { ...pending, pdfUrl, bibliography, conceptDoi, reason: 'secret' },
    }))
    assert.ok(markup.includes(pdfUrl))
    assert.match(markup, locale === 'zh' ? /待归档/ : /awaiting archiving/i)
    assert.match(markup, locale === 'zh' ? /同行评审/ : /peer review/)
    assert.match(markup, /#contact-email/)
    assert.doesNotMatch(markup, /doi\.org|BibTeX|ORCID|secret|Exact A/)
  }
})

async function problemRenderer(t: TestContext) {
  const vite = await createServer({
    root: dirname(import.meta.dirname), configFile: false, envDir: false,
    server: { middlewareMode: true, watch: null, ws: false }, optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  return vite.ssrLoadModule('/src/ProblemsPage.tsx')
}

test('catalog shortcuts replace the pending default and drawer choices combine, switch or clear paper filters', async t => {
  const { ProblemsPage } = await problemRenderer(t)
  for (const locale of ['zh', 'en']) {
    const links = (search: string) => {
      const url = new URL('https://app.test/' + locale + '/problems?q=graph&' + search)
      const html = renderToStaticMarkup(createElement(ProblemsPage, { locale, url }))
      return [...html.matchAll(/href="(\/[^"]+)"/g)].map(match => new URL(match[1].replaceAll('&amp;', '&'), url).searchParams)
    }
    const defaults = links('')
    for (const paper of ['available', 'doi']) assert.ok(defaults.some(params =>
      params.get('solutionPaper') === paper && params.get('q') === 'graph' && params.get('tag.status') === 'all'
      && !params.has('literatureSolution') && !params.has('tag.form')))
    const combined = links('solutionPaper=available&tag.subject=logic&before=L4H-20261202-120102-ABCD-Example')
      .filter(params => params.get('tag.subject') === 'logic' && params.get('q') === 'graph')
    assert.ok(combined.some(params => !params.has('solutionPaper')))
    assert.ok(combined.some(params => params.get('solutionPaper') === 'doi'))
    assert.ok(combined.every(params => !params.has('before') && params.getAll('solutionPaper').length <= 1))
  }
})

test('both locales expose PDF, edition DOI and ordered public authors independently of the first solver', async t => {
  const { SolutionPaperRecord, CatalogRow } = await problemRenderer(t)
  const pdfUrl = 'https://github.com/example/release/paper.pdf'
  for (const locale of ['en', 'zh']) {
    const render = (paper: object) => renderToStaticMarkup(createElement(SolutionPaperRecord, { locale, paper }))
    const html = render({ pdfUrl, doi, conceptDoi, bibliography, recordOrigin })
    assert.ok(html.includes('href="' + pdfUrl + '"'))
    assert.match(html, locale === 'zh' ? /解答论文.*PDF/ : /Solution paper.*PDF/)
    assert.match(html, /A\. Writer.*Research Lab.*https:\/\/orcid\.org\/0000-0002-1825-0097.*Example Group/)
    assert.match(html, locale === 'zh' ? /机构作者/ : /Organization/)
    assert.ok(html.includes('href="https://doi.org/' + doi + '"'))
    assert.ok(html.includes('href="https://doi.org/' + conceptDoi + '"'))
    assert.match(html, /2026-12-26/)
    assert.match(html, /BibTeX/)
    assert.match(html, locale === 'zh' ? /复制 DOI.*复制论文引用.*复制 BibTeX/ : /Copy DOI.*Copy paper citation.*Copy BibTeX/)
    assert.match(html, /role="status"/)
    assert.doesNotMatch(render({ pdfUrl }), /doi\.org|BibTeX|Zenodo|ORCID/)
    assert.doesNotMatch(render({ pdfUrl, doi, recordOrigin }), /BibTeX|ORCID/)
    const problem = { title: 'Question', tags: [], problemId: 'example', status: 'proved' }
    const row = (solutionPaper?: object) => renderToStaticMarkup(createElement(CatalogRow, {
      locale, problem: { ...problem, solutionPaper }, filters: { tags: [], q: 'graph', after: 'old' },
    }))
    assert.match(row({ doi, recordOrigin }), /solutionPaper=available/)
    assert.match(row({ doi, recordOrigin }), /q=graph/)
    assert.ok(row({ doi, recordOrigin }).includes('href="https://doi.org/' + doi + '"'))
    const testHtml = render({ pdfUrl, ...testRecord, conceptDoi: testConcept, bibliography })
    for (const markup of [testHtml, row(testRecord)]) {
      assert.match(markup, locale === 'zh' ? /测试 DOI/ : /Test DOI/)
      assert.match(markup, /href="https:\/\/sandbox\.zenodo\.org\/records\/670130"/)
      assert.doesNotMatch(markup, /doi\.org\/10\.5072/)
    }
    assert.match(testHtml, /href="https:\/\/sandbox\.zenodo\.org\/records\/670129"/)
    assert.match(testHtml, /Zenodo Sandbox/)
    assert.match(testHtml, /BibTeX/)
    assert.doesNotMatch(row({}), /doi\.org|after=old/)
    assert.doesNotMatch(row(), /solutionPaper=/)
  }
})

test('charted works keep valid upstream paper coordinates and drop malformed ones', () => {
  const work = { workId: 'arxiv.2401.01234', title: 'A classification theorem', locator: 'Thm 2', sourceUrl: 'https://arxiv.org/abs/2401.01234', confirmed: true }
  const pending = { workId: 'doi-10_1000-xyz', title: '待确认的作品', confirmed: false }
  assert.deepEqual(chartedWorkList([work, pending]), [work, pending])
  assert.deepEqual(chartedWorkList([
    null, 'work', { ...work, workId: '../secret' }, { ...work, workId: 'a..b' }, { ...work, title: '  ' },
    { ...work, confirmed: 'yes' }, { ...work, sourceUrl: 'javascript:alert(1)' }, { ...work, locator: 3 },
    { ...work, workId: 'x'.repeat(201) }, pending,
  ]), [pending])
  for (const value of [undefined, null, {}, 'works']) assert.deepEqual(chartedWorkList(value), [])
})

test('a proof cites its library declarations at the revisions it was compiled with', () => {
  const revision = 'facf4a9e05012045054d727ea2b68b6ed734bfa9'
  const trureturing = 'https://github.com/the-omega-institute/trureturing'
  const result = { library: 'trureturing', module: 'D5.S3.Arith.Divisors.DimitrovPairSumC2', name: 'D5.S3.Arith.Divisors.DimitrovPairSumC2.result' }
  const use = {
    libraries: [{ name: 'trureturing', revision, url: trureturing }, { name: 'omegamath', revision: 'dev', url: 'https://github.com/the-omega-institute/omegamath' }],
    declarations: [result, { library: 'omegamath', module: 'OmegaMath.Algebra.Group.Basic', name: 'OmegaMath.groupLemma' }],
    total: 2, complete: true,
  }
  assert.deepEqual(citedDeclarations(use), {
    declarations: [
      { name: result.name, url: trureturing + '/blob/' + revision + '/D5/S3/Arith/Divisors/DimitrovPairSumC2.lean' },
      // A library without a commit pin is named without a source link.
      { name: 'OmegaMath.groupLemma' },
    ],
    unlisted: 0,
  })
  // The checker lists at most 64 declarations and reports the full count.
  assert.equal(citedDeclarations({ ...use, declarations: [result], total: 70 }).unlisted, 69)
  for (const url of ['http://github.com/a/b', 'https://github.com/a/b/tree/x', 'https://example.org/a/b', 'javascript:alert(1)']) {
    assert.deepEqual(citedDeclarations({ ...use, libraries: [{ name: 'trureturing', revision, url }], declarations: [result] }).declarations, [{ name: result.name }])
  }
  assert.deepEqual(citedDeclarations({ ...use, declarations: [{ ...result, module: 'D5..S3' }, { ...result, name: '' }, null] }).declarations, [{ name: result.name }])
  for (const malformed of [undefined, null, 'trureturing', {}, { libraries: [], declarations: 'none' }]) {
    assert.deepEqual(citedDeclarations(malformed), { declarations: [], unlisted: 0 })
  }
})

test('paper quotes allow complete bare TeX expressions while preserving surrounding prose', () => {
  const formula = String.raw`\varphi(n)\psi(n)\geq n^{2}-1`
  const mixed = 'For every $n > 1$, we have $a+b > n$.'
  assert.equal(mathRenderSource(formula, true), '\\[' + formula + '\\]')
  assert.equal(mathRenderSource(formula, false), null)
  for (const bare of ['a\\leq b', 'x^{n-1}', '\\operatorname{rank}(A)\\geq 1']) {
    assert.equal(mathRenderSource(bare, true), '\\[' + bare + '\\]')
  }
  assert.equal(mathRenderSource(mixed, true), mixed)
  assert.equal(mathRenderSource(mixed, false), mixed)
  for (const plain of ['For every integer n ≥ 2.', '若 n ≥ 2，则成立。', '\\alpha is a parameter.']) {
    assert.equal(mathRenderSource(plain, true), null)
  }
})

const start = Date.parse('2026-12-07T08:09:58.000Z')
const legacy = {
  totalProblems: 3, unprovedProblems: 1, provedProblems: 2, disprovedProblems: 0, inscribedDiscoverers: 1,
}
const first = { ...legacy, updatedAt: '2026-12-07T08:00:03Z' }
const second = { ...legacy, updatedAt: '2026-12-07T08:20:01Z', inscribedDiscoverers: 2 }

const opening = {
  date: '2026-12-12', totalProblems: 11, unprovedProblems: 8, provedProblems: 2, disprovedProblems: 1,
  publishedProblems: 2, firstSolutions: 1,
}
const settled = {
  ...opening, date: '2026-12-13', unprovedProblems: 7, provedProblems: 3, publishedProblems: 0, firstSolutions: 0,
}
const counts = { totalProblems: 11, unprovedProblems: 7, provedProblems: 3, disprovedProblems: 1,
  inscribedDiscoverers: 1, updatedAt: '2026-12-13T00:00:00Z' }

test('the ledger preserves the opening balance, a settlement without a first solution and an idle UTC day', async () => {
  const growth = [opening, settled, { ...settled, date: '2026-12-14' }]
  const snapshot = { ...counts, updatedAt: '2026-12-14T01:30:00Z', growth }
  const read = (data: unknown) => readCatalogOverview(new AbortController().signal, async () => Response.json(data))
  assert.deepEqual(await read(snapshot), snapshot)
  const single = { ...counts, updatedAt: '2026-12-12T23:59:59Z', growth: [{ ...settled, date: opening.date }] }
  assert.deepEqual(await read(single), single)
  const independent = { ...counts, growth: [{ ...opening, firstSolutions: 4 }, settled] }
  assert.deepEqual(await read(independent), independent)
})

test('the ledger follows the published UTC range before and after the default start', async () => {
  for (const [start, end] of [['2026-12-02', '2026-12-03'], ['2027-01-31', '2027-02-01']]) {
    const growth = [{ ...opening, date: start }, { ...settled, date: end }]
    const data = { ...counts, updatedAt: end + 'T00:00:00Z', growth }
    const read = await readCatalogOverview(new AbortController().signal, async () => Response.json(data))
    assert.deepEqual(read, data)
  }
})

test('invalid or incomplete growth never replaces the valid ledger with an error or a partial series', async () => {
  for (const growth of [
    [], null, {}, [opening], [null, settled], [opening, opening], [opening, { ...settled, date: '2026-12-15' }],
    [{ ...opening, date: 'invalid' }, settled], [{ ...opening, date: '2026-12-12T00:00:00Z' }, settled],
    [{ ...opening, date: '2026-12-11' }, settled], [opening, { ...settled, firstSolutions: -1 }],
    [opening, { ...settled, publishedProblems: 1 }], [{ ...opening, publishedProblems: 12 }, settled],
    [{ ...opening, firstSolutions: 1.5 }, settled], [{ ...opening, unprovedProblems: 4 }, settled],
    [opening, { ...settled, disprovedProblems: 2, unprovedProblems: 6 }],
    [opening, { ...settled, firstSolutions: 4 }],
  ]) {
    const read = await readCatalogOverview(new AbortController().signal, async () => Response.json({ ...counts, growth }))
    assert.deepEqual(read, counts)
  }
})

test('day changes compare actual states and distinguish unknown opening deltas from zero', () => {
  assert.equal(trendChange(opening), undefined)
  assert.deepEqual(trendChange(settled, opening), { provedProblems: 1, unprovedProblems: -1, disprovedProblems: 0 })
  assert.deepEqual(trendChange(settled, settled), { provedProblems: 0, unprovedProblems: 0, disprovedProblems: 0 })
  assert.equal(dayPosition(0, 1), .5)
  const empty = growthScale(0, 0)
  assert.deepEqual(empty.ticks, [0, 1])
  assert.equal(growthPath([0], empty), 'M500 240')
})

test('trend counts share rounded integer ticks and retain their original heights above the lower tick', () => {
  const scale = growthScale(267, 553)
  assert.deepEqual(scale.ticks, [200, 300, 400, 500, 600])
  const ys = growthPath([267, 269, 553], scale).split(' C').map(s => Number(s.split(' ').at(-1)))
  assert.deepEqual(ys.map(y => Math.round(200 + (1 - y / 240) * 400)), [267, 269, 553])
})

test('flat, near-zero and wide ranges keep all samples within distinct integer ticks', () => {
  for (const [low, high] of [[0, 0], [1, 553], [267, 267], [500, 500], [999, 1001], [0, 1234567]]) {
    const { ticks } = growthScale(low, high)
    assert.ok(ticks.length >= 2 && ticks.length <= 7)
    assert.ok(ticks[0] >= 0 && ticks[0] <= low && ticks.at(-1)! >= high)
    assert.equal(ticks[0] === 0, low <= 1)
    const step = ticks[1] - ticks[0]
    assert.ok(step > 0 && ticks.every((tick, i) => Number.isInteger(tick) && tick === ticks[0] + step * i))
  }
})

test('the glow follows the existing curve and closes at the baseline between the end samples', () => {
  for (const values of [[0], [4, 4], [4, 7, 3, 0]]) {
    const path = growthPath(values, growthScale(0, 8))
    assert.equal(growthAreaPath(path, values.length), path + ' V240 H' + 500 / values.length + 'Z')
  }
})

test('only a persistently overlapping upper stroke exposes the color underneath', () => {
  const end = { provedProblems: 553, unprovedProblems: 269, disprovedProblems: 267 }
  const days = [{ ...end, unprovedProblems: 267 }, end]
  assert.equal(overlapsEarlierTrend(days, 'unprovedProblems', 600), false)
  assert.equal(overlapsEarlierTrend(days, 'disprovedProblems', 600), true)
  assert.equal(overlapsEarlierTrend([...days, { ...end, disprovedProblems: 300 }], 'disprovedProblems', 600), false)
})

test('the same linear scale preserves independent heights and confines the curve to each day interval', () => {
  const scale = growthScale(0, 8)
  assert.deepEqual(scale.ticks, [0, 2, 4, 6, 8])
  for (const values of [[8, 7], [2, 3], [1, 1], [0, 7, 8, 2, 2, 3, 0]]) {
    const [move, ...segments] = growthPath(values, scale).slice(1).split(' C')
    const heights = values.map(value => 240 - value * 30)
    assert.equal(Number(move.split(' ')[1]), heights[0])
    assert.equal(segments.length, values.length - 1)
    segments.forEach((segment, i) => {
      const [x1, y1, x2, y2, x, y] = segment.split(' ').map(Number)
      assert.ok(x1 < x2 && x2 < x)
      assert.equal(x, 1000 * dayPosition(i + 1, values.length))
      assert.equal(y, heights[i + 1])
      for (const control of [y1, y2]) {
        assert.ok(control >= Math.min(heights[i], y) && control <= Math.max(heights[i], y))
      }
    })
  }
})

function observation() {
  let next = Promise.withResolvers<CatalogOverviewState>()
  return {
    take: () => next.promise,
    publish: (state: CatalogOverviewState) => {
      if (state.status === 'loading') return
      next.resolve(state)
      next = Promise.withResolvers<CatalogOverviewState>()
    },
  }
}

test('accepts legacy overview counts and preserves the timestamp on new snapshots', async () => {
  const signal = new AbortController().signal
  for (const overview of [legacy, first]) {
    const result = await readCatalogOverview(signal, async (url, init) => {
      assert.equal(url, '/api/v1/problems/overview')
      assert.equal(init?.signal, signal)
      return Response.json(overview)
    })
    assert.deepEqual(result, overview)
  }
  for (const updatedAt of [null, 1, '', 'invalid', {}]) {
    await assert.rejects(
      readCatalogOverview(signal, async () => Response.json({ ...legacy, updatedAt })),
      /Invalid catalog overview timestamp/,
    )
  }
  await assert.rejects(
    readCatalogOverview(signal, async () => Response.json({ ...first, totalProblems: 0 })),
    /Inconsistent catalog overview/,
  )
})

test('uses ten-minute UTC windows and reads legacy snapshots as ready during rollout', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const initial = events.take()
  const reads = t.mock.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    assert.equal(url, '/api/v1/problems/overview')
    assert.equal(init?.credentials, 'omit')
    assert.equal(init?.cache, undefined)
    return Response.json(legacy)
  })
  const watcher = watchCatalogOverview(events.publish, reads)
  t.after(watcher.stop)
  assert.deepEqual(await initial, { snapshot: legacy, status: 'ready' })
  t.mock.timers.tick(1_999)
  assert.equal(reads.mock.callCount(), 1)
  const boundary = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await boundary, { snapshot: legacy, status: 'ready' })
  t.mock.timers.tick(599_999)
  assert.equal(reads.mock.callCount(), 2)
  const next = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await next, { snapshot: legacy, status: 'ready' })
})

test('a confirmed quiet ledger stays current and older replies cannot replace its next publication', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const response = (data: unknown, time: string) =>
    Response.json(data, { headers: { Date: 'Mon, 07 Dec 2026 ' + time + ' GMT' } })
  const responses = [
    response(first, '08:10:00'),
    response(second, '08:20:01'), response(first, '08:20:02'), response(legacy, '08:20:03'),
  ]
  const read = t.mock.fn(async () => responses.shift()!)
  const initial = events.take()
  const watcher = watchCatalogOverview(events.publish, read)
  t.after(watcher.stop)
  assert.deepEqual(await initial, { snapshot: first, status: 'ready' })
  t.mock.timers.tick(599_999)
  assert.equal(read.mock.callCount(), 1)
  const recovered = events.take()
  t.mock.timers.tick(1)
  assert.deepEqual(await recovered, { snapshot: second, status: 'ready' })
  for (let i = 0; i < 2; i++) {
    const refreshed = events.take()
    await watcher.refresh()
    assert.deepEqual(await refreshed, { snapshot: second, status: 'ready' })
  }
})

test('retains the last good snapshot after HTTP, network, or validation errors', { timeout: 3_000 }, async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const events = observation()
  const responses = [
    () => new Response(null, { status: 503 }),
    () => Response.json(first),
    () => new Response(null, { status: 503 }),
    () => new Response(null, { status: 500 }),
    () => { throw new Error('offline') },
    () => Response.json({ ...first, updatedAt: 'invalid' }),
  ]
  const initial = events.take()
  const watcher = watchCatalogOverview(events.publish, async () => responses.shift()!())
  t.after(watcher.stop)
  assert.deepEqual(await initial, { snapshot: null, status: 'error' })
  const ready = events.take()
  await watcher.refresh()
  assert.deepEqual(await ready, { snapshot: first, status: 'ready' })
  for (const status of ['delayed', 'error', 'error', 'error']) {
    const failed = events.take()
    await watcher.refresh()
    assert.deepEqual(await failed, { snapshot: first, status })
  }
})

test('stop aborts the pending read and clears scheduled refreshes', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const pending = Promise.withResolvers<Response>()
  const states: CatalogOverviewState[] = []
  let signal: AbortSignal | null | undefined
  const read = t.mock.fn(async (_: RequestInfo | URL, init?: RequestInit) => {
    signal = init?.signal
    return pending.promise
  })
  const watcher = watchCatalogOverview(state => states.push(state), read)
  watcher.stop()
  assert.equal(signal?.aborted, true)
  pending.resolve(Response.json(first))
  await new Promise<void>(resolve => setImmediate(resolve))
  t.mock.timers.tick(1_200_000)
  await watcher.refresh()
  assert.equal(read.mock.callCount(), 1)
  assert.deepEqual(states, [{ snapshot: null, status: 'loading' }])
})

test('a cold socket and its reconnect leave HTTP in charge until a snapshot is pushed', async t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: start })
  const sockets: WebSocket[] = []
  const reads: { done: ReturnType<typeof Promise.withResolvers<Response>>; signal: AbortSignal }[] = []
  const events = observation()
  const watcher = watchCatalogOverview(events.publish, async (_, options) => {
    const done = Promise.withResolvers<Response>()
    reads.push({ done, signal: options!.signal! })
    return done.promise
  }, () => {
    const socket = { close() {} } as WebSocket
    sockets.push(socket)
    return socket
  })
  t.after(watcher.stop)
  function push(socket: WebSocket, frame: unknown) {
    socket.onmessage!(new MessageEvent('message', { data: JSON.stringify(frame) }))
  }
  push(sockets[0], { type: 'unavailable' })
  assert.equal(reads[0].signal.aborted, false)
  sockets[0].onclose!(new Event('close') as CloseEvent)
  t.mock.timers.tick(1000)
  push(sockets[1], { type: 'unavailable' })
  assert.equal(reads.length, 1)
  assert.equal(reads[0].signal.aborted, false)
  const ready = events.take()
  reads[0].done.resolve(Response.json(first))
  assert.deepEqual(await ready, { snapshot: first, status: 'ready' })
  t.mock.timers.tick(1000)
  assert.equal(reads.length, 2)
  const pushed = events.take()
  push(sockets[1], second)
  assert.deepEqual(await pushed, { snapshot: second, status: 'ready' })
  assert.equal(reads[1].signal.aborted, true)
  reads[1].done.resolve(Response.json(first))
  t.mock.timers.tick(1_200_000)
  assert.equal(reads.length, 2)
})

test('live history replaces the HTTP balance atomically and drops a damaged series on the next update', async t => {
  const events = observation()
  const socket = { close() {} } as WebSocket
  const initial = events.take()
  const watcher = watchCatalogOverview(events.publish, async () => Response.json(first), () => socket)
  t.after(watcher.stop)
  assert.deepEqual((await initial).snapshot, first)
  const push = (frame: unknown) => {
    const next = events.take()
    socket.onmessage!(new MessageEvent('message', { data: JSON.stringify(frame) }))
    return next
  }
  const current = { ...counts, growth: [opening, settled] }
  assert.deepEqual(await push(current), { status: 'ready', snapshot: current })
  const next = { ...counts, updatedAt: '2026-12-13T00:10:00Z' }
  assert.deepEqual(await push({ ...next, growth: [opening] }), { status: 'ready', snapshot: next })
})

test('an attribution report opens the hosted bug form with just the public record and evidence', () => {
  const repo = 'https://github.com/org/portal'
  const source = 'https://github.com/topics/proof/blob/main/Topic.lean'
  const problem = {
    problemId: 'L4H-example', repository: { id: '42', url: 'https://github.com/topics/proof',
      sourceUrl: source, proofUrl: 'https://github.com/topics/proof/blob/main/Solution.lean' },
  }
  const draft = (input: Parameters<typeof attributionCorrectionHref>[0]) =>
    new URL(attributionCorrectionHref(input, repo, 'Correct {id}', 'Supply a public reference.'))
  const issue = draft(problem)
  assert.equal(issue.origin + issue.pathname, repo + '/issues/new')
  assert.equal(issue.searchParams.get('template'), 'bug.yml')
  assert.equal(issue.searchParams.get('title'), 'Correct L4H-example')
  assert.equal(issue.searchParams.get('observed'), 'L4H-example\n' + source + '\n\nSupply a public reference.')
  const inscription = { verdict: 'proved' as const, author: null, verifiedAt: '2026-12-08T00:00:00Z',
    proofSha: 'a'.repeat(40), commitUrl: repo + '/commit/' + 'a'.repeat(40), runId: '2', runAttempt: 1,
    runUrl: repo + '/actions/runs/2/attempts/1', pullRequestNumber: '3', pullRequestUrl: repo + '/pull/3' }
  const report = draft({ ...problem, inscription }).searchParams.get('observed')
  for (const link of [source, inscription.commitUrl, inscription.pullRequestUrl, inscription.runUrl]) {
    assert.ok(report?.split('\n').includes(link))
  }
})
