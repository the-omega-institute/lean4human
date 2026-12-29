import test, { type TestContext } from 'node:test'
import assert from 'node:assert/strict'
import { dirname } from 'node:path'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'
import { paperHref, paperReturnHref, paperRoundHref, parsePaperRoute, treePath, workStatusHref, type PaperDirectoryRoute } from './paperRoutes.ts'
import { readingFragment, readingTarget } from './paperLocations.ts'
import { languageLocation } from './locale.ts'
import { watchPaperRefresh } from './usePaperRefresh.ts'
import { archiveReading, catalogUrl } from './paperLocations.ts'
import {
  prepareNomination, sendNomination, findNomination, nominationPage, canNominate,
  readPending, rememberPending, nominationError, listNominations,
} from './paperNominations.ts'
import { discoveryUrl, changeFilter, discoveredWorks, updateUrl, followFilter, panelRoute, discoveryError, submissionCount, submissionPage } from './paperDiscoveryModel.ts'
import { referenceText } from './paperCitation.ts'

const nominations = '/api/v1/account/paper-nominations'
const nominated = { id: 'n1', status: 'nominated', createdAt: 1800000000, expiresAt: 1800604800,
  doi: '10.1234/alpha', size: null, claimId: null, sha256: null, requestId: null }
const directoryPage = { available: 1, active: 2, items: [nominated], nextCursor: null }

test('nominations keep the selected list across locales and leave round and draft routes intact', () => {
  for (const view of ['open', 'mine', 'claimed'] as const) {
    const path = '/papers/nominations' + (view === 'open' ? '' : '?view=' + view)
    assert.equal(paperHref('zh', { nominations: view }), '/zh' + path)
    assert.equal(languageLocation(new URL('https://example.org/zh' + path), 'en'), '/en' + path)
    assert.deepEqual(parsePaperRoute('papers/nominations', '?view=' + view), { nominations: view })
  }
  assert.equal(parsePaperRoute('papers/nominations', '?view=other'), null)
  assert.equal(paperHref('en', { draft: {} }), '/en/papers/mine/drafts')
})

test('quota comes from the server and no nomination can inject arguments into a skill', () => {
  assert.equal(canNominate(undefined), false)
  assert.equal(canNominate(directoryPage), true)
  assert.equal(canNominate({ available: 10, active: 3 }), false)
  assert.equal(canNominate({ available: 0, active: 0 }), false)
  assert.equal(nominationPage.safeParse(directoryPage).success, true)
  assert.equal(nominationPage.safeParse({ ...directoryPage, items: [{ ...nominated, id: 'n1\n/goal other' }] }).success, false)
  assert.equal(nominationPage.safeParse({ ...directoryPage, active: null }).success, false)
})

test('a lost DOI response is recovered by request ID, even beyond the first page, without a second write', async t => {
  const pending = await prepareNomination({ doi: ' 10.1234/alpha ' })
  assert.match(pending.requestId, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)
  const store = new Map<string, string>()
  const storage = { getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => { store.set(key, value) },
    removeItem: (key: string) => { store.delete(key) } }
  rememberPending('me/a', pending, storage)
  assert.equal(readPending('me/b', storage), undefined)
  const restored = readPending('me/a', storage)!
  assert.deepEqual(restored, pending)
  const calls: string[] = []
  t.mock.method(globalThis, 'fetch', async (path: string, options: RequestInit) => {
    assert.equal(options.credentials, 'same-origin')
    assert.equal(new Headers(options.headers).get('X-Chrono-Expected-Subject'), 'me%2Fa')
    calls.push((options.method ?? 'GET') + ' ' + path)
    if (options.method === 'POST') {
      assert.deepEqual(JSON.parse(String(options.body)), { requestId: pending.requestId, doi: nominated.doi })
      throw new TypeError('connection lost')
    }
    return Response.json(calls.length === 2 ? { ...directoryPage, nextCursor: 'n 2' }
      : { ...directoryPage, items: [{ ...nominated, requestId: pending.requestId }] })
  })
  await assert.rejects(sendNomination('me/a', restored), /connection lost/)
  const receipt = await findNomination('me/a', restored)
  assert.equal(receipt?.id, 'n1')
  assert.deepEqual(calls, ['POST ' + nominations, 'GET ' + nominations + '?view=mine', 'GET ' + nominations + '?view=mine&before=n+2'])
  rememberPending('me/a', undefined, storage)
  assert.equal(readPending('me/a', storage), undefined)
})

test('DOI links keep the original identifier across retries and conflicting receipts never confirm a write', async t => {
  const original = await prepareNomination({ doi: 'https://dx.doi.org/10.1234/Mixed.Case#section' })
  assert.ok('doi' in original)
  assert.equal(original.doi, '10.1234/Mixed.Case')
  await assert.rejects(prepareNomination({ doi: 'https://notdoi.org/10.1234/Mixed.Case' }), /nominationDoi/)
  const writes: string[] = []
  const receipt = { ...nominated, requestId: original.requestId }
  t.mock.method(globalThis, 'fetch', async (path: string, options: RequestInit) => {
    if (path === nominations + '?view=mine') return Response.json({ ...directoryPage, items: [] })
    assert.equal(path, nominations)
    writes.push(String(options.body))
    if (writes.length === 1) throw new TypeError('offline')
    return Response.json({ ...receipt, doi: original.doi.toLowerCase() })
  })
  await assert.rejects(sendNomination('owner', original), /offline/)
  assert.equal(await findNomination('owner', original), undefined)
  assert.equal((await sendNomination('owner', original)).requestId, original.requestId)
  assert.deepEqual(writes, [JSON.stringify(original), JSON.stringify(original)])
  await assert.rejects(sendNomination('owner', { ...original, doi: nominated.doi }), /nominationMismatch/)
})

test('PDF nomination requires explicit consent and the same bytes on replay, with no request on validation errors', async t => {
  const file = new File(['%PDF-1.7\nfirst'], 'source.pdf')
  const other = new File(['%PDF-1.7\nother'], 'source.pdf')
  const upload = t.mock.method(globalThis, 'fetch', async (path: string, options: RequestInit) => {
    assert.equal(path, nominations + '/pdf/' + pending.requestId + '?authorized=true')
    assert.equal(options.method, 'PUT')
    assert.equal(options.body, file)
    assert.equal(new Headers(options.headers).get('Content-Type'), 'application/pdf')
    return Response.json({ ...nominated, doi: null, ...pending })
  })
  await assert.rejects(prepareNomination({ file, authorized: false }), /nominationConsent/)
  await assert.rejects(prepareNomination({ file: new File(['other'], 'bad.pdf'), authorized: true }), /pdfError/)
  const large = new File(['%PDF-', new Uint8Array(12 * 1024 * 1024)], 'large.pdf')
  await assert.rejects(prepareNomination({ file: large, authorized: true }), /nominationSize/)
  const maximum = new File([large.slice(0, 12 * 1024 * 1024)], 'maximum.pdf')
  assert.ok('sha256' in await prepareNomination({ file: maximum, authorized: true }))
  const pending = await prepareNomination({ file, authorized: true })
  assert.ok('sha256' in pending)
  assert.match(pending.sha256, /^[a-f0-9]{64}$/)
  await assert.rejects(sendNomination('me', pending, { file: other, authorized: true }), /pdfMismatch/)
  await assert.rejects(sendNomination('me', pending, { file, authorized: false }), /nominationConsent/)
  assert.equal(upload.mock.callCount(), 0)
  assert.equal((await sendNomination('me', pending, { file, authorized: true })).id, 'n1')
  assert.equal(upload.mock.callCount(), 1)
})

test('the nomination list does not treat access loss, conflict or throttling as empty results', async t => {
  for (const [status, error, key] of [[401, 'unauthorized', 'nominationAccess'], [403, 'paper_participation_restricted', 'paper_participation_restricted'],
    [409, 'account_changed', 'nominationAccess'], [409, 'nomination_conflict', 'nomination_conflict'],
    [429, 'nomination_limit', 'nomination_limit']] as const) {
    const request = t.mock.method(globalThis, 'fetch', async (path: string) => {
      assert.equal(path, nominations + '?view=claimed')
      return Response.json({ error }, { status })
    })
    await assert.rejects(listNominations('owner', 'claimed'), err => nominationError(err) === key)
    request.mock.restore()
  }
})

test('an unavailable text index is distinct from an invalid query or an empty page', () => {
  const copy = {discoverIndexUnavailable:'index', discoverInvalid:'invalid', unavailable:'retry'}
  for (const error of ['paper_search_index_unavailable','paper_supplement_index_unavailable']) {
    assert.equal(discoveryError(error, copy), 'index')
  }
  for (const error of ['invalid_paper_discovery_query','invalid_paper_update_query']) {
    assert.equal(discoveryError(error, copy), 'invalid')
  }
  assert.equal(discoveryError('database_unavailable', copy), 'retry')
})

test('daily feeds contain only selected public terms and never carry reader state or a page cursor', () => {
  const query='?discover=1&panel=updates&day=2026-12-15&kind=proved&category=math.NT&locale=zh&cursor=page&subject=private&group=source'
  const route=parsePaperRoute('papers',query)!.directory!
  assert.ok(route.view==='works')
  assert.equal(updateUrl(route,'en','.atom'),'/api/v1/paper-discovery/updates.atom?category=math.NT&kind=proved&day=2026-12-15&locale=en')
  assert.equal(followFilter(route),'category=math.NT')
  assert.deepEqual(panelRoute(route,''),{view:'works',discovery:'category=math.NT&group=source',q:undefined})
  assert.equal(followFilter({...route,view:'work',workId:'abc'}),'workId=abc')
  assert.equal(updateUrl({...route,discovery:'panel=following'},'zh'),'/api/v1/account/paper-follows/updates?locale=zh&cursor=page')
})

test('whole-work counts link to the selected status independently of discovery matches', () => {
  const work = { view: 'work', workId: 'article', q: 'Lie', cursor: 'next' } as const
  const filtered = { ...work, discovery: 'problemStatus=proved&category=math.NT' }
  for (const status of ['unproved', 'proved', 'disproved', 'unknown'] as const) {
    assert.equal(workStatusHref('zh', filtered, status), `/zh/papers/works/article?status=${status}#work-problems`)
  }
  assert.equal(workStatusHref('en', work, 'proved'), '/en/papers/works/article?q=Lie&cursor=next&status=proved#work-problems')
  assert.match(paperHref('zh', { directory: filtered }), /discover=1&problemStatus=proved&category=math.NT/)
})

test('a new filter resets both page cursors while detail never forwards list pagination', () => {
  const route = { view:'works', q:'A & B', discovery:'group=category&category=math.NT&facetCursor=f&facetQ=ma', cursor:'c' } as const
  const changed=changeFilter(route,'category','math.CA',true)
  assert.equal(changed.cursor, undefined)
  assert.equal(new URLSearchParams(changed.discovery).has('facetCursor'), false)
  const detail = new URL(discoveryUrl({...route,view:'work',workId:'fixed',problemCursor:'p'},'zh'),'https://app.test')
  assert.deepEqual([...detail.searchParams], [['category','math.NT'],['q','A & B'],['locale','zh'],['problemCursor','p']])
  const removed=changeFilter(changed,'category','math.NT',true)
  assert.deepEqual(new URLSearchParams(removed.discovery).getAll('category'),['math.CA'])
})

test('original citation keeps ordered names and escapes TeX, fallback never invents a title or authors', () => {
  const data = referenceText({title:'A & {B} $x_1$ 100%',authors:[{name:'Kovač'},{name:'Wu'}],doi:'10.1234/x'},'unrelated')
  assert.ok(data.bibtex?.includes('{Kovač} and {Wu}'))
  assert.ok(data.bibtex?.includes('A \\& \\{B\\} \\$x\\_1\\$ 100\\%'))
  assert.ok(!data.plain.includes('unrelated'))
  assert.deepEqual(referenceText({},'raw book'),{plain:'raw book'})
})

test('a solution citation uses the exact edition, names and publisher for plain text and BibTeX', () => {
  const doi = '10.5281/zenodo.42'
  const citation = referenceText({
    title: 'A & B', authors: [{name:'R. X'}, {name:'A and B Institute'}], submittedDate:'2026-12-26',
    publisher: 'Zenodo', version: 3, doi,
  }, '')
  assert.equal(citation.plain, 'R. X, A and B Institute. A & B. v3. Zenodo. 2026-12-26. https://doi.org/' + doi)
  assert.ok(citation.bibtex?.startsWith('@misc{'))
  for (const term of ['author = {{R. X} and {A and B Institute}}', 'title = {A \\& B}', 'year = {2026}',
    'version = {3}', 'publisher = {Zenodo}', 'doi = {' + doi + '}']) {
    assert.ok(citation.bibtex?.includes(term), term)
  }
})

test('a plain citation separates fields without adding a second sentence ending', () => {
  for (const title of ['When does natural subtraction undo addition?', 'A result.', 'Proof!', '成立吗？', '成立。', '成立！']) {
    const citation = referenceText({ title, authors: [{ name: 'A. B.' }], version: 1 }, '')
    assert.equal(citation.plain, `A. B. ${title} v1`)
    assert.ok(citation.bibtex?.includes(`title = {${title}}`))
  }
  assert.equal(referenceText({ title: 'A. B. and C?', journal: 'Journal' }, '').plain, 'A. B. and C? Journal')
})

test('a test citation points to the sandbox record and identifies the sandbox in both formats', () => {
  const doi = '10.5072/zenodo.670130'
  const citation = referenceText({
    title: 'Test edition', authors: [{ name: 'Example' }], publisher: 'Zenodo Sandbox', doi,
    recordUrl: 'https://sandbox.zenodo.org/records/670130',
  }, '')
  const url = 'https://sandbox.zenodo.org/records/670130'
  assert.equal(citation.plain, `Example. Test edition. Zenodo Sandbox. DOI ${doi}. ${url}`)
  assert.equal(citation.bibtex, `@misc{Example__105072zenodo670130,
  author = {{Example}},
  title = {Test edition},
  publisher = {Zenodo Sandbox},
  doi = {${doi}},
  url = {${url}}
}`)
})

test('discovery never presents an untrusted reference as an executable link', () => {
  const minimal={id:'abc',title:'X',identityConfirmed:true,roundCount:0,sourceUrl:null,
    problemCounts:{proved:1,unproved:0,disproved:0,unknown:0},matchedProblemCount:1,matchedProblemIds:['p'],
    matchKind:'all',missing:[],metadata:{}}
  const page={total:1,works:[minimal],nextCursor:null,facets:{}}
  assert.ok(discoveredWorks.safeParse(page).success)
  const metadata={references:[{citation:'x',url:'javascript:alert(1)'}]}
  assert.ok(!discoveredWorks.safeParse({...page,works:[{...minimal,metadata}]}).success)
})

test('discovery search keeps multi-selects on language changes and return from the fixed source', () => {
  const input = '?discover=1&category=math.NT&category=math.CA&problemStatus=unproved&author=Kova%C4%8D&q=2406.17593v1&cursor=c2'
  const list = parsePaperRoute('papers', input)!
  const zh = new URL(paperHref('zh', list), 'https://example.org')
  assert.deepEqual(zh.searchParams.getAll('category'), ['math.NT', 'math.CA'])
  const work = parsePaperRoute('papers/works/key', input + '&problemCursor=p2')!
  const en = new URL(paperHref('en', work), zh)
  for (const key of ['category','problemStatus','author','q','cursor']) {
    assert.deepEqual(en.searchParams.getAll(key), new URLSearchParams(input).getAll(key))
  }
  assert.equal(en.searchParams.get('problemCursor'), 'p2')
  assert.equal(paperHref('zh', parsePaperRoute('papers','?q=plain&category=x')!), '/zh/papers?q=plain')
})

test('historical PDFs bind to the public work and exact edition, never infer missing pages', () => {
  const base = 'https://cdn.unidrop.io/paper-stage/lean4human/'
  const sourceUrl = 'https://arxiv.org/pdf/2408.07658v1'
  const work = {id:'A1', sourceUrl:sourceUrl+'#page=10'}
  const entry = {authors:'Authors',sourceUrl,sha256:'a'.repeat(64),pageCount:10,license:'https://creativecommons.org/licenses/by/4.0/'}
  const problems = ['#page=10','#page=11','', '2#page=1'].map((hash,i) =>
    ({problemId:'p'+i,sourceUrl:sourceUrl+hash,title:'Title',status:'unproved' as const}))
  assert.equal(catalogUrl(base,work),base+'papers/catalog/1.json')
  const result = archiveReading(base,work,problems,{A1:[{...entry,sourceUrl:sourceUrl+'2'},entry]})!
  assert.equal(result.data.locations.length,1)
  assert.equal(result.data.locations[0].pdf[0].page,10)
  assert.equal(result.data.problems.length,4)
  assert.equal(reading.parse(result.data).pdf?.url,base+'papers/'+'a'.repeat(64)+'.pdf')
  assert.equal(archiveReading(base,work,problems,{A2:[entry]}),undefined)
  assert.equal(archiveReading(base,work,problems,{A1:[{...entry,sourceUrl:sourceUrl+'2'}]}),undefined)
  assert.equal(archiveReading(base,work,problems,{A1:[{...entry,license:'javascript:bad'}]}),undefined)
  assert.equal(catalogUrl('https://evil.example/',work),undefined)
})
import { progressChanged, reviewActivity, submissionGroup, treePage } from './papers.ts'
import { byteRange, excerpt, sourceLines, textReading, privateLocations, reading, rotateRect, type ReadingLocation, type Rect } from './paperLocations.ts'

test('PDF publishing requires explicit server support while text editing remains available', () => {
  const data = { treeId:'t', revision:1, node:'root', locationRevision:0, locations:[] }
  assert.equal(privateLocations.parse(data).pdfUploadEnabled, false)
  assert.equal(privateLocations.parse({...data,pdfUploadEnabled:false}).pdfUploadEnabled, false)
  assert.equal(privateLocations.parse({...data,pdfUploadEnabled:true}).pdfUploadEnabled, true)
  assert.equal(privateLocations.safeParse({...data,pdfUploadEnabled:'false'}).success, false)
})

test('selection preserves Unicode byte offsets, complete math, line endings and repeated words', () => {
  const raw = '问$f(n) ≥ n²$是否成立？'
  const range = byteRange(raw, 3, 5)
  assert.deepEqual(range, {start: 3, end: 17})
  assert.equal(excerpt(raw, range), '$f(n) ≥ n²$')
  assert.equal(excerpt('甲\r\n😀甲', byteRange('甲\r\n😀甲', 4, 5)), '甲')
  assert.equal(excerpt('ab \\[c+d\\]', byteRange('ab \\[c+d\\]', 5, 6)), '\\[c+d\\]')
  assert.throws(() => excerpt(raw, { start: 1, end: 2 }))
})

test('overlapping references split into complete pieces, keep all markers and reject a missing public problem', () => {
  const text = 'abcdef'
  const location = (id: string, start: number, end: number): ReadingLocation =>
    ({id, text: { start, end }, problemId:'p', locator:'§1'})
  const locations = [location('1', 1, 4), location('2', 2, 5), location('3', 2, 5)]
  const {parts: pieces, notes} = textReading(text, locations)
  assert.ok(pieces)
  assert.deepEqual(notes, locations)
  assert.equal(pieces.map(p => p.body).join(''), text)
  assert.deepEqual(pieces.map(p => p.markers.map(m => m.id)).flat(), ['1','2','3'])
  assert.deepEqual(pieces.find(p => p.body === 'cd')?.ids, ['1','2','3'])
  const data = {locationRevision: 1, locations, problems: [{problemId:'p', title:'A', status:'unproved'}]}
  assert.equal(reading.safeParse(data).success, true)
  assert.equal(reading.safeParse({...data, problems:[]}).success, false)
})

test('sidebar follows nested and adjacent markers without renumbering or changing the chapter', () => {
  const text = '甲abc乙'
  const outer = {id:'table', problemId:'count', locator:'§1', text:{start:0, end:6}}
  const inner = {id:'sum', problemId:'open', locator:'§2', text:{start:3, end:5}}
  const sameEnd = {...inner, id:'other', text:{start:4, end:5}}
  const adjacent = {...outer, id:'example', text:{start:6, end:9}}
  const pdfOnly = {id:'page', problemId:'count', locator:'p1', pdf:[{page:1, rects:[]}]}
  const locations = [outer, inner, sameEnd, adjacent, pdfOnly]
  const {parts, notes} = textReading(text, locations)
  assert.ok(parts)
  assert.equal(parts.map(p => p.body).join(''), text)
  assert.deepEqual(notes, [inner, sameEnd, outer, adjacent])
  assert.deepEqual(notes, parts.flatMap(p => p.markers))
  assert.deepEqual(notes.map(row => locations.indexOf(row) + 1), [2,3,1,4])
  assert.deepEqual(textReading(text, [pdfOnly]).notes, [])
  assert.deepEqual(textReading('', locations), {parts:null, notes:[outer, inner, sameEnd, adjacent]})
})

test('source lines keep manuscript whitespace and UTF-8 highlights across overlapping and adjacent citations', () => {
  const text = '甲\r\n\r\n\t<x>  😀\nend\r'
  const location = (id: string, start: number, end: number): ReadingLocation =>
    ({ id, text: { start, end }, problemId: 'p', locator: '§1' })
  const a = location('a', 0, 4) // Ends inside CRLF.
  const b = location('b', 7, 17)
  const c = location('c', 11, 21)
  const d = location('d', 17, 18)
  const { parts } = textReading(text, [a,b,c,d])
  assert.ok(parts)
  const lines = sourceLines(parts)
  assert.deepEqual(lines.map(line => line.runs.map(run => run.body).join('')), ['甲', '', '\t<x>  😀', 'end', ''])
  assert.deepEqual(lines.map(line => line.markers.map(m => m.id)), [['a'], [], ['b','d'], ['c'], []])
  assert.deepEqual(lines[2].runs.map(run => run.ids), [['b'], ['b','c']])
  assert.deepEqual(lines[3].runs[0].ids, ['c'])
})

test('PDF links accept only application files or the public paper bucket', () => {
  const id = 'abcdefabcdefabcdefabcdef'
  const digest = 'a'.repeat(64)
  const file = '/api/paper-files/' + digest
  const path = '/lean4human/lean4human/papers/' + digest + '.pdf'
  const accepted = (url: string) => reading.safeParse({
    locationRevision: 1, locations: [], problems: [], pdf: {url, sha256:'a'.repeat(64), pageCount:1},
  }).success
  assert.ok(accepted(file))
  assert.equal(accepted('/api/paper-files/'+id),false)
  assert.equal(accepted('/api/paper-files/'+'b'.repeat(64)),false)
  assert.ok(accepted('https://cdn.unidrop.io' + path))
  for (const url of ['javascript:void(0)', '//example.org', file + '/../other',
    'https://cdn.unidrop.io.evil.test' + path, 'https://cdn.unidrop.io' + path + '?other',
    'https://cdn.unidrop.io/owner/other/papers/' + digest + '.pdf',
    ...[id, digest.slice(1), digest + 'a', digest.toUpperCase()].map(invalid => 'https://cdn.unidrop.io' + path.replace(digest, invalid))]) {
    assert.equal(accepted(url), false, url)
  }
})

test('PDF crop coordinates track the page through four rotations', () => {
  const rect: Rect = [0.125, 0.25, 0.5, 0.75]
  assert.deepEqual(rotateRect(rect, 90), [0.25, 0.125, 0.75, 0.5])
  for (const deg of [0, 90, 180, 270]) assert.deepEqual(rotateRect(rotateRect(rect, deg), -deg), rect)
})

test('tree reading preserves version, filters and catalog origin while requesting only the pinned page', () => {
  const treeId = '6b17ecd029676c97f0c62451'
  const workId = 'arxiv.1'
  const path = 'papers/works/' + workId + '/trees/' + treeId + '/9'
  const from = { view: 'work' as const, workId, treeCursor: 't1', q: 'reference', cursor: 'c1' }
  const tree = { treeId, revision: 9, workId, node: 'appendix', after: 513,
    disposition: 'derived' as const, pending: 'false' as const, from }
  const href = paperHref('zh', { tree })
  const parsed = parsePaperRoute(path, new URL(href, 'https://test.invalid').search)!
  assert.equal(paperHref('en', parsed), href.replace('/zh/', '/en/'))
  assert.equal(paperReturnHref('en', parsed), paperHref('en', { directory: from }) + '#work-rounds')
  assert.equal(treePath(parsed.tree!, true), '/api/v1/paper-works/' + workId + '/trees/' + treeId
    + '/9?node=appendix&after=513&disposition=derived&pending=false')
  const point = parsePaperRoute(path, '?point=A&node=appendix&after=513')!
  assert.equal(paperHref('zh', point), '/zh/' + path + '?point=A')
  for (const bad of ['?after=NaN', '?after=-1', '?pending=maybe', '?node=../', '?disposition=missing']) {
    assert.equal(parsePaperRoute(path, bad), null)
  }
})

const fixedRoot = { id: '6b255177c8f55fc100df2112', workId: 'arxiv.1', treeId: '6b254e86469d6f21fd1aab6c',
  revision: 12, title: 'Article', status: 'pending' }
const wholeRound = { id: '6b255177c8f55fc100df2111', title: 'Article', status: 'pending', pointCount: 3 }

test('work reading keeps the edition, chapter, filters and both cursors on the work URL', () => {
  const path = 'papers/works/' + fixedRoot.workId
  const query = '?q=Lie&status=proved&problemCursor=p&treeCursor=t&roundCursor=t&submission=' + fixedRoot.id
    + '&node=intro&after=20&pending=false&disposition=create'
  const page = parsePaperRoute(path, query)!
  assert.equal(paperHref('en', page).split('?')[0], '/en/' + path)
  assert.deepEqual(new URLSearchParams(paperHref('en', page).split('?')[1]).toString().split('&').sort(),
    query.slice(1).split('&').sort())
  const point = parsePaperRoute(path, '?submission=' + fixedRoot.id + '&point=p03')!
  assert.equal(paperHref('zh', point), '/zh/' + path + '?submission=' + fixedRoot.id + '&point=p03')
  for (const bad of ['?submission=bad', '?submission=' + fixedRoot.id + '&node=../', query + 'x']) {
    assert.equal(parsePaperRoute(path, bad), null)
  }
})

test('work PDF and pinned chapter only resolve their own annotation even with identical IDs', () => {
  for (const chapter of [false, true]) {
    const hash = readingFragment(chapter) + 'p1'
    assert.equal(readingTarget(hash, chapter), 'p1')
    assert.equal(readingTarget(hash, !chapter), '')
    assert.equal(readingTarget('#work-entries', chapter), '')
  }
})

test('only a visible submission on this work page can supply its inline reader', () => {
  const work = { id: fixedRoot.workId, title: 'Article', sourceUrl: null, identityConfirmed: true, roundCount: 1, treeCount: 1,
    problemCounts: { unproved: 3, proved: 1, disproved: 1, unknown: 0 } }
  const data = paperWorkDetail.parse({ work, trees: [fixedRoot], rounds: [wholeRound], problems: [],
    nextProblemCursor: null, nextRoundCursor: null })
  assert.equal(submissionPage(data).selected?.id, fixedRoot.id)
  assert.equal(submissionPage(data, wholeRound.id).selected?.id, wholeRound.id)
  assert.equal(submissionPage(data, 'f'.repeat(24)).selected, undefined)
  assert.equal(submissionPage({ ...data, trees: [], rounds: [] }).selected, undefined)
})

test('story and leaderboard links open the pinned version or the original whole round', () => {
  const [root, whole] = paperList.parse({ papers: [fixedRoot, wholeRound], nextCursor: null }).papers
  const path = 'papers/works/arxiv.1/trees/' + fixedRoot.treeId + '/12'
  assert.equal(paperRoundHref('zh', root), '/zh/' + path)
  assert.equal(paperReturnHref('en', parsePaperRoute(path, '')!), '/en/papers/works/arxiv.1#work-rounds')
  assert.equal(paperRoundHref('en', whole), '/en/papers/' + wholeRound.id)
})

test('a fixed revision returns to the same live round after a language switch', () => {
  const { workId, treeId } = fixedRoot
  const path = 'papers/works/' + workId + '/trees/' + treeId + '/12'
  const from = { view: 'rounds', status: 'pending', before: '6b255177c8f55fc100df2113' } as const
  const href = paperRoundHref('zh', fixedRoot, from)
  const url = new URL(href, 'https://test.invalid')
  assert.equal(url.pathname, '/zh/' + path)
  assert.equal(url.searchParams.get('from'), '/papers/rounds?status=pending&before=' + from.before)
  assert.equal(languageLocation(url, 'en'), href.replace('/zh/', '/en/'))
  const parsed = parsePaperRoute(path, url.search)!
  assert.equal(treePath(parsed.tree!, true), '/api/v1/paper-works/' + workId + '/trees/' + treeId + '/12')
  assert.equal(paperReturnHref('en', parsed), paperHref('en', { directory: from }) + '#paper-title-' + treeId + '-12')
  assert.equal(paperRoundHref('zh', wholeRound, from), paperHref('zh', { id: wholeRound.id, from }))
  for (const origin of ['/papers/works/other', '/papers/rounds?status=withdrawn', '/papers/mine', '//example.org']) {
    const route = parsePaperRoute(path, '?from=' + encodeURIComponent(origin))!
    assert.equal(paperReturnHref('zh', route), '/zh/papers/works/' + workId + '#work-rounds')
  }
})

test('current revisions stay separate from all returned rounds across locale, cursor and back links', () => {
  const current = { view: 'rounds', status: 'changes-requested', revisionView: 'current', before: fixedRoot.id } as const
  const href = paperHref('zh', { directory: current })
  assert.deepEqual(parsePaperRoute('papers/rounds', href.slice(href.indexOf('?')))?.directory, current)
  for (const row of [wholeRound, fixedRoot]) {
    const url = new URL(paperRoundHref('zh', row, current), 'https://test.invalid')
    const changed = new URL(languageLocation(url, 'en'), url)
    const parsed = parsePaperRoute(changed.pathname.slice(4), changed.search)!
    const anchor = 'treeId' in row ? row.treeId + '-' + row.revision : row.id
    assert.equal(paperReturnHref('en', parsed), href.replace('/zh/', '/en/') + '#paper-title-' + anchor)
  }
  const history = parsePaperRoute('papers/rounds', '?status=changes-requested')!
  assert.equal(paperHref('en', history), '/en/papers/rounds?status=changes-requested')
  for (const query of ['revisionView=current', 'status=pending&revisionView=current',
    'status=changes-requested&revisionView=invalid', 'status=changes-requested&revisionView=current&revisionView=current']) {
    assert.equal(parsePaperRoute('papers/rounds', query), null)
  }
})

test('one public page preserves a long relation list and unknown coverage without inflating work totals', () => {
  const references = Array.from({ length: 201 }, (_, i) => 'p' + i)
  const node = { title: 'Book', status: 'pending', revision: 1, pointCount: 0, pages: null }
  const rows = [
    { ...node, key: 'root', children: ['x'] }, { ...node, key: 'x', children: [], pointCount: 500 },
  ]
  const point = { key: 'a', locator: 'Theorem 1', node: 'x', statement: {zh:'猜想',en:'Conjecture'},
    form: 'conjecture', reason: 'pending', disposition: 'uncertain', pending: true,
    derive: ['p1'], cite: references, usedBy: [], citedBy: [] }
  const page = { treeId: '6b17ecd029676c97f0c62451', revision: 2, rootStatus: 'pending', node: 'x',
    nodes: rows, points: [point], nextCursor: 1, metrics: {
      coverage: { checked: 0, total: null, missing: [] }, points: { verified: 31, total: 500 },
      problems: { proved: 2, disproved: 1, unknown: 0, unproved: 10 },
    } }
  assert.deepEqual(treePage.parse(page), page)
  const returned = { ...page, rootStatus: 'changes-requested', revisionLocations: ['Appendix A, Lemma 231'] }
  assert.deepEqual(treePage.parse(returned), returned)
  const previousEdition = { workId: fixedRoot.workId, treeId: fixedRoot.treeId, revision: fixedRoot.revision }
  const linked = { ...returned, previousEdition, supersedes: fixedRoot.id }
  assert.deepEqual(treePage.parse(linked), linked)
  assert.equal(treePage.safeParse({ ...linked, previousEdition: undefined }).success, false)
  assert.equal(treePage.safeParse({ ...linked, supersedes: undefined }).success, false)
  assert.equal(treePage.safeParse({ ...linked, previousEdition: { ...previousEdition, workId: '../' } }).success, false)
  assert.equal(treePage.safeParse({ ...returned, revisionLocations: [{ raisedBy: 'private' }] }).success, false)
  assert.equal(treePage.safeParse({ ...page, nodes: rows.slice(0, 1) }).success, false)
  assert.equal(treePage.safeParse({ ...page, node: 'root' }).success, false)
  assert.equal(treePage.safeParse({ ...page, nodes: [rows[0], { ...rows[1], children: ['root'] }] }).success, false)
  const withEvidence = (target: string) => ({ ...page, points: [{ ...point,
    disposition: 'external', evidence: { target, leanDeclaration: 'Nat.add_comm' } }] })
  const lean = 'https://github.com/leanprover/lean4/blob/eb6cafb7290e8bd5f2937522d8d804f58f02bafc/src/Init/Data/Nat/Basic.lean#L158-L163'
  assert.deepEqual(treePage.parse(withEvidence(lean)), withEvidence(lean))
  assert.equal(treePage.safeParse(withEvidence(lean.replace('https:', 'http:'))).success, false)
  assert.equal(treePage.safeParse(withEvidence('javascript:alert(1)')).success, false)
})
import { manuscriptEdits, moveSection, outlineOf, pdfDigest, pointBatches, requestBytes, readPoints, pendingKey, resolveResults, pendingRequest, snapshot,
  rememberRequest, recover, readReviewReceipt, type Point } from './paperTree.ts'

test('frozen review recovery only reads the pinned node and does not treat transport failure as an absent receipt', async t => {
  const tree = '6b17ecd029676c97f0c62451'
  const fetch = t.mock.method(globalThis, 'fetch')
  const read = () => readReviewReceipt('owner', tree, 3, 'root', new AbortController().signal)
  for (const status of [401, 404, 429, 500]) {
    fetch.mock.mockImplementationOnce(async () => new Response('', { status }))
    await assert.rejects(read())
  }
  fetch.mock.mockImplementationOnce(async () => Response.json({ error: 'not_found' }, { status: 404 }))
  assert.equal(await read(), null)
  const original = { id: '6b17ecd029676c97f0c62452', treeScope: { public: false } }
  fetch.mock.mockImplementationOnce(async () => Response.json(original))
  assert.deepEqual(await read(), original)
  assert.equal(fetch.mock.callCount(), 6)
  for (const { arguments: [path, options] } of fetch.mock.calls) {
    assert.equal(path, '/api/v1/account/paper-trees/' + tree + '/reviews?revision=3&node=root')
    assert.equal(options?.method ?? 'GET', 'GET')
  }
})

test('a manuscript keeps one original across sections, edits and recovered snapshots', () => {
  const draft = { treeId:'6b17ecd029676c97f0c62451', revision:1, requestId:crypto.randomUUID(), frozen:false,
    nodes:[{ key:'root', title:'Book', children:['a'] }, { key:'a', title:'Intro', children:[] }],
    pins:{a:{revision:1,digest:'saved'}}, source:{sourceUrl:'https://example.com', sourceSha256:'a'.repeat(64)} }
  const head = snapshot.parse(draft)
  const edits = new Map([['root', 'new text'], ['a', '']])
  assert.deepEqual(manuscriptEdits(head, edits, true), [{clearContent:true}])
  assert.deepEqual(manuscriptEdits(head, edits, false), [{edit:{node:'a', text:undefined}}, {edit:{node:'root',text:'new text'}}])
  const pdf = snapshot.parse({...draft, pins:{}, pdfSha256:'a'.repeat(64)})
  assert.equal(outlineOf(pdf).pdfSha256, pdf.pdfSha256)
  assert.deepEqual(outlineOf(pdf).source, draft.source)
  assert.deepEqual(manuscriptEdits(pdf, new Map(), true), [{}])
  assert.equal(snapshot.safeParse({...pdf,pdfSha256:'bad'}).success, false)
})

test('PDF selection checks the signature and source digest, including files larger than 12 MiB', async () => {
  const file = new File(['%PDF-1.4\n'], 'original.pdf')
  const sha = await pdfDigest(file)
  assert.match(sha, /^[0-9a-f]{64}$/)
  assert.equal(await pdfDigest(file, sha), sha)
  await assert.rejects(pdfDigest(file, '0'.repeat(64)), /pdfMismatch/)
  await assert.rejects(pdfDigest(new File(['html'], 'fake.pdf')), /pdfError/)
  const large = new File([file, new Uint8Array(12 * 1024 * 1024)], 'large.pdf')
  assert.match(await pdfDigest(large), /^[0-9a-f]{64}$/)
})

test('private draft links carry only an opaque id and a pinned revision across languages', () => {
  const id = '6b17ecd029676c97f0c62451'
  const route = parsePaperRoute('papers/mine/drafts/' + id + '/37', '?node=private&q=private')
  assert.equal(paperHref('zh', route!), '/zh/papers/mine/drafts/' + id + '/37')
  assert.equal(paperHref('en', route!), '/en/papers/mine/drafts/' + id + '/37')
  for (const bad of ['new/1', 'secret', id + '/0', id + '/9007199254740992']) {
    assert.equal(parsePaperRoute('papers/mine/drafts/' + bad, ''), null)
  }
  assert.notEqual(pendingKey('author-a'), pendingKey('author-b'))
})

test('a chapter keeps its subtree and stable keys when moved, and cannot adopt an ancestor', () => {
  const nodes = [{ key: 'root', title: 'Book', children: ['a', 'b'] },
    { key: 'a', title: 'A', children: ['intro'] }, { key: 'intro', title: 'Introduction', children: [] },
    { key: 'b', title: 'B', children: [] }]
  assert.equal(moveSection(nodes, 'a', 'intro'), nodes)
  assert.equal(moveSection(nodes, 'root', 'b'), nodes)
  assert.equal(moveSection(nodes, 'a', 'unknown'), nodes)
  assert.deepEqual(moveSection(nodes, 'b', 'root', 0)[0].children, ['b', 'a'])
  const moved = moveSection(nodes, 'a', 'b')
  assert.deepEqual(moved.map(n => n.children), [['b'], ['intro'], [], ['a']])
  assert.deepEqual(nodes[0].children, ['a', 'b'])
})

const item: Point = { key: 'a', locator: 'p.1 (a)', statement: { zh: '猜想 $\\frac{n}{2}$\n', en: 'Test' },
  origin: 'test', reason: 'No proof yet', disposition: 'uncertain', form: 'conjecture' }
test('request plans preserve text and order at the exact UTF-8, batch and item limits', () => {
  const rows = Array.from({ length: 512 }, (_, i) => ({ ...item, key: String(i), locator: 'p.1 (' + i + ')' }))
  const batches = pointBatches('intro', 8, rows)
  assert.deepEqual(batches.map(b => b.points.length), [128, 128, 128, 128])
  assert.deepEqual(batches.map(b => b.expectedRevision), [8, 9, 10, 11])
  assert.deepEqual(batches.flatMap(b => b.points), rows)
  assert.equal(requestBytes(item), Buffer.byteLength(JSON.stringify(item)))
  const exact = { ...item, key: '0', reason: item.reason + 'a'.repeat(65_536 - requestBytes(item)) }
  const long = Array.from({ length: 16 }, (_, i) => ({ ...exact, key: i.toString(16) }))
  const first = pointBatches('root', 8, long)
  assert.deepEqual(first.map(b => b.points.length), [15, 1])
  assert.ok(first.every(b => requestBytes(b) <= 1_048_576))
  assert.throws(() => pointBatches('root', 8, [{ ...exact, reason: exact.reason + 'x' }]), /0/)
  assert.deepEqual(pointBatches('root', 8, []), [])
})

test('a lost or incomplete receipt never confirms an entry and retry skips proven writes', () => {
  const rows = [item, { ...item, key: 'b' }, { ...item, key: 'c' }]
  const [batch] = pointBatches('root', 1, rows)
  const reply = { requestId: batch.requestId, revision: 2, treeId: '6b17ecd029676c97f0c62451',
    results: [{ index: 0, key: 'a', status: 'saved' }, { index: 1, key: 'b', status: 'rejected', error: 'locator' },
      { index: 2, key: 'c', status: 'saved' }] }
  assert.deepEqual(resolveResults(batch, reply).rejected.map(row => row.key), ['b'])
  assert.throws(() => resolveResults(batch, { ...reply, requestId: crypto.randomUUID() }))
  assert.throws(() => resolveResults(batch, { ...reply, results: reply.results.slice(0, 2) }))
})

test('points paginate within the requested immutable revision and drop the server-only node field', async t => {
  const urls: string[] = []
  t.mock.method(globalThis, 'fetch', async (url: string) => {
    urls.push(url)
    return Response.json({ points: [{ ...item, node: 'intro', key: String(urls.length) }], nextOffset: urls.length === 1 ? 1 : null })
  })
  const rows = await readPoints('author', '6b17ecd029676c97f0c62451', 18, 'intro')
  assert.deepEqual(rows.map(row => row.key), ['1', '2'])
  assert.equal('node' in rows[0], false)
  assert.deepEqual(urls.map(url => url.split('?')[1]), ['revision=18&node=intro&offset=0', 'revision=18&node=intro&offset=1'])
})

test('recovery is bound to the account and the original request, never to a cached private payload', async t => {
  const saved = new Map()
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage')
  Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: {
    getItem: (k: string) => saved.get(k), setItem: (k: string, v: string) => saved.set(k, v), removeItem: (k: string) => saved.delete(k),
  } })
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'sessionStorage', previous)
    else Reflect.deleteProperty(globalThis, 'sessionStorage')
  })
  const requestId = crypto.randomUUID()
  const reply = { treeId: '6b17ecd029676c97f0c62451', requestId, revision: 18 }
  rememberRequest('a', requestId, false)
  assert.equal(pendingRequest('b'), undefined)
  assert.equal(pendingRequest('a'), requestId)
  assert.deepEqual([...saved.values()], [requestId])
  t.mock.method(globalThis, 'fetch', async (url: string, init: RequestInit) => {
    assert.equal(new Headers(init.headers).get('x-chrono-expected-subject'), 'a')
    assert.equal(init.cache, 'no-store')
    return Response.json(reply)
  })
  assert.deepEqual(await paperRequest('/api/v1/account/paper-trees', 'a', {
    method: 'POST', body: '{}', receipt: true,
  }), reply)
  assert.deepEqual(await recover('a', requestId), reply)
  await assert.rejects(recover('a', crypto.randomUUID()))
  rememberRequest('b', requestId, true)
  assert.equal(pendingRequest('a'), requestId)
  rememberRequest('a', requestId, true)
  assert.equal(pendingRequest('a'), undefined)
})

test('public review activity separates recent contacts, task holders and the two review stages', () => {
  const observedAt = '2026-12-12T01:02:03.000Z'
  const recent = { agents: 0, observedAt }
  const workload = { agents: 2, tasks: 3, initial: 2, adjudicating: 1, observedAt }
  for (const values of [{ recent, workload }, { recent: null, workload }, { recent, workload: null },
    { recent: { agents: 4, observedAt }, workload: { agents: 0, tasks: 0, initial: 0, adjudicating: 0, observedAt } }]) {
    const sample = { windowSeconds: 90, ...values }
    assert.deepEqual(reviewActivity.parse(sample), sample)
  }
  for (const invalid of [{ recent: null, workload: null }, { recent: { ...recent, observedAt: 'unknown' } },
    { workload: { ...workload, initial: 3 } }, { workload: { ...workload, agents: 4 } },
    { recent: { ...recent, agents: -1 } }, { workload: { ...workload, account: 'private' } },
    { roundId: 'private' }]) {
    assert.equal(reviewActivity.safeParse({ recent, workload, windowSeconds: 90, ...invalid }).success, false)
  }
})

test('my rounds separate work waiting on the author from in-flight and closed rounds', () => {
  for (const status of ['returned', 'blocked', 'changes-requested']) assert.equal(submissionGroup(status), 'authorAction')
  for (const status of ['pending', 'verified', 'adjudicating', 'materializing']) assert.equal(submissionGroup(status), 'awaiting')
  for (const status of ['superseded', 'withdrawn', 'completed', 'legacy']) assert.equal(submissionGroup(status), 'pastRounds')
})

test('round observation revalidates only changed details and distinguishes missing receipts from zero', () => {
  const history = { submittedAt: '2026-12-01', review: null, milestones: [] }
  const current = { ...paper, history }
  const same = { status: paper.status, isOwner: true, history, receiptCount: null }
  assert.equal(progressChanged(current, same), false)
  for (const change of [{ status: 'pending' }, { isOwner: false }, { receiptCount: 0 },
    { history: { ...history, review: { supports: 1, objections: 0, days: [] } } }]) {
    assert.equal(progressChanged(current, { ...same, ...change }), true)
  }
  assert.throws(() => progressChanged(current, {}))
})
import { countedPaperList, paperWorkDetail, paperWorks, activityEvidence, activityList, activityReport, commentList, paperComment, paperDetail, paperList, paperRequest, personalPaperList, versionList, hasPublicProblem, ownerActions, paperHistoryDays, paperProgress, paperStages, roundProblemItems, type Paper, type PlanResult } from './papers.ts'
// The knowledge-graph model has no entry of its own in the npm test list; it runs with this file.
import { currentRevisionList, externalSource, publicRevision, readCurrentRevision, unresolvedPoints } from './papers.ts'

const paper: Paper = {
  id: 'frozen-round', title: 'An example', status: 'changes-requested', pointCount: 1, isOwner: true,
  sourceSha256: 'e'.repeat(64), sourceUrl: 'https://example.org/v1', points: [],
}

test('only a tree node may lack its own source URL in the round detail', () => {
  const { sourceUrl, ...row } = paper
  assert.equal(paperDetail.safeParse(row).success, false)
  assert.equal(paperDetail.safeParse({ ...row, treeScope: {} }).success, false)
  const scope = { node: 'chapter', public: false }
  const detail = paperDetail.parse({ ...row, treeScope: scope })
  assert.equal(detail.sourceUrl, undefined)
  assert.deepEqual(detail.treeScope, scope)
  assert.equal(paperDetail.parse({ ...row, sourceUrl, treeScope: scope }).sourceUrl, sourceUrl)
})

test('paper round links return to the originating search, proof filter and independent cursors', () => {
  const id = '6b17ecd029676c97f0c62451'
  const routes: PaperDirectoryRoute[] = [
    { view: 'work', workId: 'arxiv.1', status: 'unproved', problemCursor: 'p2', roundCursor: 'r2', q: 'A & B', cursor: 'w2' },
    { view: 'rounds', status: 'completed', before: 'r3' },
  ]
  for (const from of routes) {
    const url = new URL(paperHref('zh', { id, from }), 'https://app.test')
    const parsed = parsePaperRoute('papers/' + id, url.search)!
    assert.equal(paperReturnHref('en', parsed), paperHref('en', { directory: from }) + '#paper-title-' + id)
  }
  for (const from of ['//example.org', '/papers/mine', '/papers/rounds?status=withdrawn', '/papers/works/..']) {
    const parsed = parsePaperRoute('papers/' + id, '?from=' + encodeURIComponent(from))!
    assert.equal(paperReturnHref('zh', parsed), '/zh/papers')
  }
})

test('paper refresh serializes reads, backs off, resumes on visibility and stops on cleanup', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const doc = Object.assign(new EventTarget(), { visibilityState: 'visible' })
  const win = new EventTarget()
  const calls: AbortSignal[] = []
  let finish!: () => void
  const stop = watchPaperRefresh(signal => {
    calls.push(signal)
    if (calls.length === 1) return Promise.reject(new Error('offline'))
    return new Promise<void>(resolve => { finish = resolve })
  }, 1000, doc, win)
  await Promise.resolve()
  t.mock.timers.tick(1999)
  assert.equal(calls.length, 1)
  t.mock.timers.tick(1)
  assert.equal(calls.length, 2)
  t.mock.timers.tick(5000)
  assert.equal(calls.length, 2)
  finish()
  await Promise.resolve()
  t.mock.timers.tick(1000)
  assert.equal(calls.length, 3)
  doc.visibilityState = 'hidden'
  doc.dispatchEvent(new Event('visibilitychange'))
  assert.equal(calls[2].aborted, true)
  finish()
  await Promise.resolve()
  win.dispatchEvent(new Event('online'))
  t.mock.timers.tick(5000)
  assert.equal(calls.length, 3)
  doc.visibilityState = 'visible'
  doc.dispatchEvent(new Event('visibilitychange'))
  assert.equal(calls.length, 4)
  stop()
  assert.equal(calls[3].aborted, true)
  win.dispatchEvent(new Event('online'))
  t.mock.timers.tick(5000)
  assert.equal(calls.length, 4)
})

test('owner actions follow round state while public visitors only read the plan and outcomes', () => {
  assert.deepEqual(ownerActions({ ...paper, status: 'pending' }), { withdraw: true, revise: false })
  assert.deepEqual(ownerActions({ ...paper, status: 'verified' }), { withdraw: true, revise: false })
  assert.deepEqual(ownerActions({ ...paper, status: 'verified', canWithdraw: false }), { withdraw: false, revise: false })
  assert.deepEqual(ownerActions({ ...paper, status: 'verified', canWithdraw: true }), { withdraw: true, revise: false })
  assert.deepEqual(ownerActions(paper), { withdraw: false, revise: true })
  assert.deepEqual(ownerActions({ ...paper, status: 'blocked' }), { withdraw: false, revise: true })
  for (const status of ['materializing', 'completed']) {
    assert.deepEqual(ownerActions({ ...paper, status }), { withdraw: false, revise: false })
  }
  for (const status of ['pending', 'verified', 'changes-requested', 'returned', 'withdrawn', 'blocked']) {
    assert.deepEqual(ownerActions({ ...paper, status, isOwner: false }), { withdraw: false, revise: false })
  }
})

test('paper progress reports the current phase for primary and branching round states', () => {
  assert.deepEqual(paperStages, ['review', 'execute', 'complete'])
  const cases = [
    ['pending', 'review', 'active'],
    ['adjudicating', 'review', 'attention'],
    ['changes-requested', 'review', 'attention'],
    ['verified', 'execute', 'active'],
    ['materializing', 'execute', 'active'],
    ['blocked', 'execute', 'attention'],
    ['completed', 'complete', 'success'],
    ['returned', null, 'attention'],
    ['withdrawn', null, 'neutral'],
    ['superseded', null, 'neutral'],
    ['accepted', null, 'neutral'],
  ] as const
  for (const [status, stage, tone] of cases) {
    assert.deepEqual(paperProgress(status), { status, stage, tone })
  }
})

test('new or unrecognized state codes cannot supply a phase or enable owner actions', () => {
  for (const status of ['in-review', '', '__proto__', 'constructor', 'toString']) {
    assert.deepEqual(paperProgress(status), { status: 'unknown', stage: null, tone: 'neutral' })
    assert.deepEqual(ownerActions({ ...paper, status }), { withdraw: false, revise: false })
  }
  assert.deepEqual(ownerActions({ ...paper, status: 'accepted' }), { withdraw: false, revise: false })
})

test('the history groups instants by UTC day and keeps untimed reports out of the chronology', () => {
  const history = {
    submittedAt: '2026-12-02T00:30:00+08:00',
    milestones: [
      { status: 'completed', at: '2026-12-02T16:00:00Z' },
      { status: 'verified', at: '2026-12-02T12:00:00Z' },
    ],
    review: { supports: 3, objections: 1, days: [
      { date: '2026-12-02', supports: 2, objections: 0 },
      { date: '2026-12-01', supports: 0, objections: 1 },
    ] },
  }
  const { days, undated } = paperHistoryDays(history)
  assert.deepEqual(days.map(day => day.date), ['2026-12-01', '2026-12-02'])
  assert.deepEqual(days[0].events, [{ status: 'submitted', at: history.submittedAt }])
  assert.deepEqual(days[1].events.map(event => event.status), ['verified', 'completed'])
  assert.deepEqual(days.map(day => day.review), [{ supports: 0, objections: 1 }, { supports: 2, objections: 0 }])
  assert.equal(undated, 1)
  const early = paperHistoryDays({ submittedAt: history.submittedAt, milestones: [], review: null })
  assert.equal(early.days.length, 1)
  assert.equal(early.days[0].review, undefined)
})

test('only site problem receipts from this round appear in inventory order, including partial execution', () => {
  const points = ['proposed', 'reuse', 'external', 'new', 'derived', 'uncertain'].map(locator => ({ locator }))
  const receipts: PlanResult[] = [
    { locator: 'new', kind: 'create', problemId: 'E6ED', publicationStage: 'queued' },
    { locator: 'external', kind: 'external', target: 'https://example.org/work' },
    { locator: 'reuse', kind: 'local', problemId: '48E4' },
    { locator: 'derived', kind: 'derived', target: 'new' },
    { locator: 'uncertain', kind: 'uncertain' },
  ]
  const results = new Map(receipts.map(receipt => [receipt.locator, receipt]))
  assert.deepEqual(roundProblemItems(points, results), [
    { number: 2, result: receipts[2] }, { number: 4, result: receipts[0] },
  ])
  assert.deepEqual(roundProblemItems(points, new Map()), [])
})

test('a new problem ID becomes a public link only with a ready receipt', () => {
  for (const publicationStage of [undefined, 'queued', 'provisioning', 'failed', 'deleted', 'future']) {
    assert.equal(hasPublicProblem({ locator: 'item', kind: 'create', problemId: 'E6ED', publicationStage }), false)
  }
  assert.equal(hasPublicProblem({ locator: 'item', kind: 'create', problemId: 'E6ED', publicationStage: 'ready' }), true)
  assert.equal(hasPublicProblem({ locator: 'item', kind: 'local', problemId: '48E4' }), true)
  assert.equal(hasPublicProblem({ locator: 'item', kind: 'create', publicationStage: 'ready' }), false)
})

test('a failed paper read rejects before state is replaced and the same read can recover', async t => {
  const path = '/api/v1/papers'
  const fetch = t.mock.method(globalThis, 'fetch')
  const read = () => paperRequest(path, null).then(paperList.parse)
  for (const body of ['<html>unavailable</html>', '{}', '{"papers":[null],"nextCursor":null}']) {
    fetch.mock.mockImplementationOnce(async () => new Response(body))
    await assert.rejects(read())
  }
  fetch.mock.mockImplementationOnce(async () => Response.json({ error: 'sign_in_required' }, { status: 401 }))
  await assert.rejects(read(), { message: 'sign_in_required' })
  fetch.mock.mockImplementationOnce(async () => Response.json({ papers: [], nextCursor: null }))
  assert.deepEqual(await read(), { papers: [], nextCursor: null })
  fetch.mock.mockImplementationOnce(async () => new Response(null, { status: 204 }))
  await paperRequest(path + '/withdraw', 'subject', { method: 'POST', body: '{}' })
})

import { submissionWait } from './papers.ts'

const submissionQuota = { base: 1, creditsPerSlot: 3, cap: 20 }

test('owner balance and occupied slots are independent of the current page and never inferred from status alone', () => {
  const slot = { id: 'older', title: 'Chapter', status: 'pending', claimed: false, deciding: false, approvals: 1, approvalThreshold: 3 }
  const account = { papers: [], nextCursor: 'older', credits: 3, pendingLimit: 2, submissionQuota,
    creditBreakdown: { earned: 4, missed: 2, orcid: 1 }, pendingSlots: [slot],
    governance: { restriction: 'normal', cases: [] } }
  assert.deepEqual(personalPaperList.parse(account), account)
  const [waiting] = personalPaperList.parse(account).pendingSlots
  assert.equal(submissionWait(waiting), 'waitingClaim')
  assert.equal(submissionWait({ ...waiting, claimed: true }), 'waitingReport')
  assert.equal(submissionWait({ ...waiting, status: 'adjudicating' }), 'waitingAdjudicator')
  assert.equal(submissionWait({ ...waiting, status: 'adjudicating', claimed: true }), 'waitingAdjudication')
  assert.equal(submissionWait({ ...waiting, deciding: true, claimed: true }), 'waitingDecision')
  for (const bad of [{ credits: 4 }, { pendingLimit: -1 }, { pendingSlots: [{ ...slot, status: 'verified' }] },
    { submissionQuota: undefined }, { submissionQuota: { ...submissionQuota, creditsPerSlot: 0 } },
    { submissionQuota: { ...submissionQuota, base: 21 } },
    { pendingSlots: [{ ...slot, claimed: undefined }] }, { creditBreakdown: undefined }]) {
    assert.equal(personalPaperList.safeParse({ ...account, ...bad }).success, false)
  }
  assert.equal(personalPaperList.parse({ ...account, pendingSlots: [], pendingLimit: 0,
    governance: { restriction: 'banned', cases: [] } }).pendingSlots.length, 0)
})

async function paperRenderer(t: TestContext) {
  const vite = await createServer({
    root: dirname(import.meta.dirname), configFile: false, envDir: false,
    server: { middlewareMode: true, watch: null, ws: false }, optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  return vite
}

test('text chapters default to literal source, keep actual formulas typeset and leave PDF controls alone', async t => {
  const vite = await paperRenderer(t)
  const { TreeSection } = await vite.ssrLoadModule('/src/PaperDirectory.tsx')
  const { default: copy } = await vite.ssrLoadModule('/src/messages/en/papers.json')
  Object.defineProperty(globalThis, 'location', { value: new URL('https://example.org/'), configurable: true })
  Object.defineProperty(globalThis, 'history', { value: { state: null }, configurable: true })
  t.after(() => { Reflect.deleteProperty(globalThis, 'location'); Reflect.deleteProperty(globalThis, 'history') })
  const { treeId, workId, revision } = fixedRoot
  const root = { title: 'Source', key: 'root', status: 'verified', children: [], revision, pointCount: 0 }
  const render = (text: string | null, reading?: unknown) => renderToStaticMarkup(createElement(TreeSection, {
    locale: 'en', copy, route: { treeId, workId, revision }, data: {
      nodes: [root], node: 'root', rootStatus: root.status, text, reading, points: [],
      metrics: { coverage: { missing: [] }, points: {}, problems: {} },
    },
  }))
  const literal = render('echo $HOME\n  <a>\t😀')
  assert.ok(literal.includes('echo $HOME') && literal.includes('  &lt;a&gt;\t😀'))
  assert.ok(literal.includes(copy.readingWrap))
  const math = render('Consider $x+1$.')
  assert.ok(math.includes(copy.readingRaw) && !math.includes(copy.readingWrap))
  const broken = render('甲', { locations: [{ id: 'a', problemId: 'p', text: { start: 1, end: 2 } }],
    problems: [{ problemId: 'p', title: 'Test', status: 'unproved' }] })
  assert.ok(broken.includes(copy.readingMissing) && broken.includes('甲') && broken.includes('Test'))
  const pdf = render(null, { locations: [], problems: [], pdf: { url: '/api/paper-files/' + 'a'.repeat(64), pageCount: 2 } })
  assert.ok(pdf.includes(copy.pdfNext) && !pdf.includes(copy.readingRaw))
})

test('paper catalogues keep submission outside the short agreement and open the full terms on a direct link', async t => {
  const vite = await paperRenderer(t)
  const { default: PapersPage } = await vite.ssrLoadModule('/src/PapersPage.tsx')
  for (const locale of ['zh', 'en']) {
    const other = locale === 'zh' ? 'en' : 'zh'
    const render = (hash: string) => renderToStaticMarkup(createElement(PapersPage, { account: {}, locale, route: {}, hash }))
    const page = render('')
    const terms = page.match(/id="contribution-terms"[^>]*>([\s\S]*?)<details><summary>([^<]+)<\/summary>([\s\S]*?)<\/details>\s*<\/section>/)
    assert.ok(terms)
    const [, overview, label, full] = terms
    for (const word of ['CC BY 4.0', 'GitHub', 'Zenodo', 'DOI']) assert.ok(overview.includes(word))
    assert.doesNotMatch(overview, /authorize-doi|mailto:|<ul>/)
    assert.match(label, locale === 'zh' ? /全文/ : /full agreement/i)
    assert.ok(full.includes('href="/' + other + '/papers#contribution-terms"'))
    assert.match(full, /mailto:contact@lean4human\.org/)
    assert.match(full, /creativecommons\.org\/licenses\/by\/4\.0\//)
    assert.ok(page.indexOf('id="paper-submit"') > page.indexOf(terms[0]) + terms[0].length)
    assert.match(render('#contribution-terms'), /id="contribution-terms"[^>]*>[\s\S]*?<details open(?:="")?><summary>/)
  }
})

test('revision links and prompts distinguish the actionable subset in both languages', async t => {
  const vite = await paperRenderer(t)
  const { RevisionFilters } = await vite.ssrLoadModule('/src/PaperDirectory.tsx')
  const { RevisionSubmission } = await vite.ssrLoadModule('/src/PaperInventory.tsx')
  for (const locale of ['en', 'zh']) {
    const { default: copy } = await vite.ssrLoadModule('/src/messages/' + locale + '/papers.json')
    const status = 'changes-requested'
    const links = (current?: number) => renderToStaticMarkup(createElement(RevisionFilters, {
      locale, copy, current, total: 8, route: { view: 'rounds', status, revisionView: 'current', before: 'older' },
    }))
    const html = links(0)
    assert.match(html, locale === 'zh' ? /可接手修订\s*<b>0/ : /Open for revision\s*<b>0/)
    assert.match(html, locale === 'zh' ? /全部退修轮次\s*<b>8/ : /All returned rounds\s*<b>8/)
    assert.equal(html.match(/aria-current="page"/g)?.length, 1)
    assert.match(html, /status=changes-requested&amp;revisionView=current"/)
    assert.match(html, /status=changes-requested"/)
    assert.doesNotMatch(html, /before=/)
    assert.doesNotMatch(links(), /revisionView=current/)
    for (const row of [wholeRound, fixedRoot]) {
      const prompt = renderToStaticMarkup(createElement(RevisionSubmission, { locale, copy, row: { ...row, status } }))
      assert.ok(prompt.includes('lean4human-paper-submit (supersedes=' + row.id + ')'))
      assert.ok(prompt.includes(copy.openRevision))
      assert.ok(prompt.includes(copy.revisionScope))
      assert.ok(!prompt.includes(copy.submissionConsent))
      assert.ok(!prompt.includes(fixedRoot.treeId))
    }
  }
})

test('a child reader follows the public predecessor, retains the round filter and only offers its root for revision', async t => {
  const vite = await paperRenderer(t)
  const { TreeSection } = await vite.ssrLoadModule('/src/PaperDirectory.tsx')
  const { default: copy } = await vite.ssrLoadModule('/src/messages/zh/papers.json')
  const { treeId, workId, revision } = fixedRoot
  const route = { treeId, workId, revision, node: 'intro',
    from: { view: 'rounds', status: 'changes-requested', revisionView: 'current', before: wholeRound.id } } as const
  const previousEdition = { treeId: '1'.repeat(24), workId, revision: 5 }
  const node = { title: 'Original', pointCount: 0, revision: 4 }
  const root = { ...node, key: 'root', status: 'changes-requested', children: ['intro'], roundId: fixedRoot.id }
  const child = { ...node, key: 'intro', status: 'verified', children: [], roundId: wholeRound.id }
  const page = treePage.parse({ treeId, revision, node: 'intro', rootStatus: root.status, nodes: [child, root], points: [],
    previousEdition, supersedes: '2'.repeat(24), metrics: { coverage: { checked: 1, total: 1, missing: [] },
      points: { verified: 0, total: 0 }, problems: { proved: 0, disproved: 0, unknown: 0, unproved: 0 } } })
  const render = (data: typeof page) => renderToStaticMarkup(createElement(TreeSection, { locale: 'zh', copy, route, data }))
  const html = render(page)
  assert.ok(html.includes(paperHref('zh', { tree: { ...previousEdition, from: route.from } })))
  assert.ok(html.includes(copy.checkingVersions))
  assert.ok(render({ ...page, nodes: [child, { ...root, roundId: null }] }).includes(copy.unknownVersion))
  const hidden = render({ ...page, rootStatus: 'completed', previousEdition: undefined, supersedes: undefined })
  assert.ok(!hidden.includes(copy.previousRound))
  assert.ok(!hidden.includes(copy.checkingVersions))
})

test('my papers shows the live rule, actual occupancy and nonnegative availability in both languages', async t => {
  const slot = { id: 'older', title: 'Earlier chapter', status: 'pending', claimed: false, deciding: false, approvals: 1, approvalThreshold: 3 }
  const account = { papers: [], nextCursor: null, credits: 0, pendingLimit: 1,
    submissionQuota: { base: 4, creditsPerSlot: 7, cap: 19 },
    creditBreakdown: { earned: 0, missed: 0, orcid: 0 },
    pendingSlots: [slot, { ...slot, id: 'newer', title: 'Later inventory', status: 'adjudicating' }],
    governance: { restriction: 'downgraded', cases: [] } }
  const page = personalPaperList.parse(account)
  const vite = await paperRenderer(t)
  const { SubmissionBalance } = await vite.ssrLoadModule('/src/PapersPage.tsx')
  for (const locale of ['en', 'zh']) {
    const render = (data: typeof page) => renderToStaticMarkup(createElement(SubmissionBalance, { locale, page: data }))
    const html = render(page)
    assert.match(html, /<h2 id="submission-balance" tabindex="-1">/i)
    assert.match(html, locale === 'en' ? /Available[^<]*0[^<]*2[^<]*1/ : /可用[^<]*0[^<]*2[^<]*1/)
    assert.match(html, /4[^<]*7[^<]*19/)
    assert.match(html, /Earlier chapter/)
    assert.match(html, /Later inventory/)
    assert.match(render({ ...page, pendingLimit: 0, governance: { restriction: 'banned', cases: [] } }),
      locale === 'en' ? /Available[^<]*0[^<]*2[^<]*0/ : /可用[^<]*0[^<]*2[^<]*0/)
    assert.match(render({ ...page, pendingLimit: 4, governance: { restriction: 'normal', cases: [] } }),
      locale === 'en' ? /Available[^<]*2[^<]*2[^<]*4/ : /可用[^<]*2[^<]*2[^<]*4/)
  }
})

test('personal paper links keep the section across languages and only available cases offer an appeal', async t => {
  const vite = await paperRenderer(t)
  const { default: PapersPage, PaperCases } = await vite.ssrLoadModule('/src/PapersPage.tsx')
  const account = { session: { user: { subject: 'owner' } } }
  for (const locale of ['en', 'zh'] as const) {
    const other = locale === 'en' ? 'zh' : 'en'
    for (const hash of ['#assignment-heading', '#submission-balance', '#paper-cases']) {
      const current = new URL('https://example.org' + paperHref(locale, { mine: true }) + hash)
      assert.equal(languageLocation(current, other), '/' + other + '/papers/mine' + hash)
    }
    const mine = renderToStaticMarkup(createElement(PapersPage, { account, locale, route: { mine: true }, hash: '#assignment-heading' }))
    assert.match(mine, /<h2 id="assignment-heading" tabindex="-1">/i)
    assert.ok(mine.includes('href="/' + locale + '/account"'))
    const render = (...states: string[]) => renderToStaticMarkup(createElement(PaperCases, {
      locale, subject: 'owner', onSaved: () => {},
      cases: states.map(appealStatus => ({ id: appealStatus, paperId: 'round', reason: 'why', evidence: 'receipt',
        restriction: 'downgraded', appealStatus })),
    }))
    assert.match(render(), /<h2 id="paper-cases" tabindex="-1">/i)
    assert.match(render(), locale === 'en' ? /No current cases/ : /当前没有案件/)
    const cases = render('available', 'notice', 'pending', 'upheld', 'restored')
    assert.equal(cases.match(/<form/g)?.length, 1)
    assert.match(cases, locale === 'en' ? /Appeal under review/ : /申诉处理中/)
    assert.doesNotMatch(render('pending', 'unknown'), /<form/)
  }
})

test('activity keeps the private receipt lookup and separates reviews, proofs and account settings', async t => {
  const vite = await paperRenderer(t)
  const { default: Activity } = await vite.ssrLoadModule('/src/AgentActivityPage.tsx')
  const url = new URL('https://example.org/en/account/agent-activity#agent-disclosures')
  Object.defineProperty(globalThis, 'location', { value: url, configurable: true })
  t.after(() => { Reflect.deleteProperty(globalThis, 'location') })
  for (const locale of ['en', 'zh'] as const) {
    const path = '/' + locale + '/account/agent-activity#agent-disclosures'
    assert.equal(languageLocation(url, locale), path)
    const render = (checkingSession: boolean, signedIn = true) => renderToStaticMarkup(createElement(Activity, {
      locale, navigation: createElement('nav'), account: { checkingSession,
        session: { enabled: true, user: signedIn ? { subject: 'owner' } : null } },
    }))
    const html = render(false)
    assert.match(html, /<h1 id="account-heading" tabindex="-1">/i)
    assert.match(html, locale === 'en' ? /Activity and receipts/ : /活动与回执/)
    assert.ok(html.includes('href="/' + locale + '/papers/mine#assignment-heading"'))
    assert.ok(html.includes('href="/' + locale + '/papers/mine#submission-balance"'))
    assert.ok(html.includes('href="/' + locale + '/papers/mine#paper-cases"'))
    assert.ok(html.includes('href="/' + locale + '/account/contributions"'))
    assert.ok(html.includes('href="/' + locale + '/account/settings#github-heading"'))
    assert.match(html, /<details id="agent-disclosures"[^>]*open/)
    assert.match(html, /agent-activity-list[\s\S]*paper-standing-heading/)
    assert.doesNotMatch(render(true), /owner|agent-disclosures|agent-activity-list/)
    const guest = render(false, false)
    assert.doesNotMatch(guest, /owner|agent-disclosures|agent-activity-list/)
    assert.ok(guest.includes('lang=' + locale + '&amp;returnTo=agent-activity'))
    url.hash = ''
    assert.doesNotMatch(render(false), /<details id="agent-disclosures"[^>]*open/)
    url.hash = '#agent-disclosures'
  }
})

test('summary, detail, versions and comments decode the fields read by their respective pages', () => {
  const summary = { id: 'current', title: 'A', status: 'new-status', pointCount: 1 }
  const page = { papers: [summary], nextCursor: 'next-page' }
  assert.deepEqual(paperList.parse(page), page)
  const personal = { ...page, credits: -1, pendingLimit: 1, submissionQuota, governance: { restriction: 'normal', cases: [] },
    creditBreakdown: { earned: 0, missed: 1, orcid: 0 }, pendingSlots: [] }
  assert.deepEqual(personalPaperList.parse(personal), personal)
  assert.equal(personalPaperList.safeParse({ ...personal, governance: { cases: [null] } }).success, false)

  const detail = { ...paper, blockedLocator: null, moderationReason: null,
    points: [{ locator: '§2', statement: 'x', quote: 'y', form: 'definition' }],
    history: { milestones: [], submittedAt: '2026-12-01T00:00:00Z', review: null } }
  assert.deepEqual(paperDetail.parse(detail), detail)
  const license = 'CC-BY-4.0'
  assert.deepEqual(paperDetail.parse({ ...detail, contentLicense: license }), { ...detail, contentLicense: license })
  assert.deepEqual(paperDetail.parse({ ...detail, contentLicense: null }), { ...detail, contentLicense: null })
  for (const invalid of [
    { points: null }, { points: [{}] }, { feedback: [{ coverage: 'A', checks: [null] }] },
    { history: { ...detail.history, review: { supports: 1, objections: 0, days: [{ date: 'bad', supports: 1, objections: 0 }] } } },
  ]) assert.equal(paperDetail.safeParse({ ...detail, ...invalid }).success, false)
  assert.equal(versionList.safeParse({ ...page, papers: [{ ...summary, contributor: {} }] }).success, false)
  assert.deepEqual(versionList.parse(page), page)
  const comment = { id: 'c', contributor: 'alias', message: 'text', createdAt: '2026-12-01T00:00:00Z', locator: null }
  assert.deepEqual(paperComment.parse(comment), comment)
  const licensedCorrection = { ...comment, contentLicense: license }
  assert.deepEqual(paperComment.parse(licensedCorrection), licensedCorrection)
  assert.deepEqual(commentList.parse({ comments: [comment, licensedCorrection], nextCursor: null }).comments,
    [comment, licensedCorrection])
  assert.deepEqual(commentList.parse({ comments: [comment], nextCursor: null }).comments, [comment])
  assert.equal(commentList.safeParse({ comments: [{ ...comment, message: {} }], nextCursor: null }).success, false)
})

test('account activity preserves original reports and rejects malformed nested records', () => {
  const round = { ...paper, createdAt: '2026-12-01T00:00:00Z', canReadPaper: true,
    submission: null, assignment: null, review: null, receipts: [] }
  assert.equal(activityList.parse({ papers: [round], nextCursor: null }).papers[0].id, round.id)
  const assignment = { at: null, expiresAt: '2026-12-12T12:00:00Z', claimed: false, timeoutPenalty: 0 }
  const ticket = activityList.parse({ papers: [{ ...round, assignment }], nextCursor: null }).papers[0]
  assert.deepEqual(!ticket.balanceOnly && ticket.assignment, assignment)
  assert.equal(activityList.safeParse({ papers: [{ ...round, receipts: [null] }], nextCursor: null }).success, false)
  const redacted = { id: 'private-round', balanceOnly: true, earnedCredit: true, creditedCorrection: true, missedAssignments: 0 }
  assert.deepEqual(activityList.parse({ papers: [redacted], nextCursor: null }).papers, [redacted])
  const original = { report: { extra: 'raw', checks: [{ extra: 3, disposition: { kind: 'local', target: 'L4H' } }] } }
  assert.deepEqual(activityReport.parse(original), original)
  assert.equal(activityReport.safeParse({ report: { checks: [null] } }).success, false)
})

test('a round links only when readable and an invitation or a decision cannot stand in for a returned report', () => {
  const round = { ...paper, status: 'completed', createdAt: '2026-12-01T00:00:00Z', canReadPaper: true,
    submission: null, assignment: null, review: null, receipts: [] }
  const assignment = { at: null, expiresAt: '2026-12-12T12:00:00Z', claimed: true, timeoutPenalty: 1 }
  const review = { approved: null, at: null, coverage: 'Appendix', objectionResponse: null }
  const evidence = (fields: Record<string, unknown>) => activityEvidence(
    activityList.parse({ papers: [{ ...round, ...fields }], nextCursor: null }).papers[0])
  assert.deepEqual(evidence({}), { roundId: round.id, report: null })
  assert.deepEqual(evidence({ balanceOnly: true, assignment, review }), { roundId: null, report: null })
  assert.deepEqual(evidence({ canReadPaper: false, review }), { roundId: null, report: 'activityReviewUnknown' })
  assert.equal(evidence({ assignment: { ...assignment, claimed: false } }).report, null)
  assert.equal(evidence({ assignment, status: 'pending', missedAssignments: 1 }).report, 'activityAwaitingReport')
  assert.equal(evidence({ review: { ...review, approved: true } }).report, 'activitySupported')
  assert.equal(evidence({ review: { ...review, approved: false } }).report, 'activityObjected')
  assert.equal(evidence({ review: { ...review, approved: false, materialOnly: true } }).report, 'activityMaterialOnly')
})

test('public findings expose scientific results and the personal activity copy includes the caller’s role', () => {
  const finding = { locator: 'Thm 2', claim: 'Assumption omitted', evidence: 'Requires $x > 0$',
    status: 'confirmed', resolutionEvidence: 'The inventory applies it at $x = 0$.' }
  const stored = { ...finding, role: 'raised', raisedBy: 'private', resolvedBy: 'other' }
  assert.deepEqual(paperDetail.parse({ ...paper, findingResults: [stored] }).findingResults, [finding])
  const review = { approved: false, coverage: 'Appendix', objectionResponse: null, at: null,
    findings: [stored], materialOnly: false }
  const round = { ...paper, createdAt: '2026-12-01T00:00:00Z', canReadPaper: true,
    submission: null, assignment: null, review, receipts: [] }
  const [item] = activityList.parse({ papers: [round], nextCursor: null }).papers
  assert.ok(!item.balanceOnly)
  assert.deepEqual(item.review?.findings, [{ ...finding, role: 'raised' }])
  const invalid = { ...finding, status: 'unsupported' }
  assert.equal(paperDetail.safeParse({ ...paper, findingResults: [invalid] }).success, false)
})

test('public paper reads omit account credentials while private reads bind the current subject', async t => {
  const requests: RequestInit[] = []
  t.mock.method(globalThis, 'fetch', async (_path: string, options: RequestInit) => {
    requests.push(options)
    return Response.json({})
  })
  await paperRequest('/api/v1/papers', null)
  await paperRequest('/api/v1/account/papers', 'member')
  assert.deepEqual(requests.map(request => request.credentials), ['omit', 'same-origin'])
  assert.equal(new Headers(requests[0].headers).has('x-chrono-expected-subject'), false)
  assert.equal(new Headers(requests[1].headers).get('x-chrono-expected-subject'), 'member')
})

test('PDF transport keeps the authenticated subject, raw bytes and request failure', async t => {
  const body = new Blob(['%PDF-1.7'])
  t.mock.method(globalThis,'fetch',async (path:string,options:RequestInit) => {
    assert.equal(path,'/api/paper-files/123')
    assert.equal(options.credentials,'same-origin')
    assert.equal(new Headers(options.headers).get('x-chrono-expected-subject'),'owner')
    assert.equal(new Headers(options.headers).get('content-type'),'application/pdf')
    assert.equal(options.body,body)
    return Response.json({error:'file_too_large'},{status:413})
  })
  await assert.rejects(paperRequest('/api/paper-files/123','owner',{method:'PUT',body}),{status:413,message:'file_too_large'})
})

test('public lists with and without counts mix whole rounds and fixed roots, personal lists stay separate', () => {
  const page = { papers: [fixedRoot, wholeRound], nextCursor: wholeRound.id }
  const statusCounts = { pending: 3, adjudicating: 0, 'changes-requested': 0, verified: 0, materializing: 0, completed: 0, blocked: 0 }
  assert.deepEqual(paperList.parse(page), page)
  assert.deepEqual(countedPaperList.parse({ ...page, statusCounts }), { ...page, statusCounts })
  const counted = { ...page, statusCounts: { ...statusCounts, 'changes-requested': 8 }, currentRevisionCount: 0 }
  assert.deepEqual(countedPaperList.parse(counted), counted)
  for (const currentRevisionCount of [-1, 0.5, '0', null]) {
    assert.equal(countedPaperList.safeParse({ ...counted, currentRevisionCount }).success, false)
  }
  assert.equal(personalPaperList.safeParse({ ...page, credits: 0, pendingLimit: 2, governance: { restriction: 'normal', cases: [] } }).success, false)
  for (const bad of [{ workId: '../' }, { treeId: 'bad' }, { revision: 0 }, { revision: 1.5 }, { workId: undefined }]) {
    assert.equal(paperList.safeParse({ ...page, papers: [{ ...fixedRoot, ...bad }] }).success, false)
  }
})

test('the current list rejects missing counts and unrelated rows instead of labeling history actionable', () => {
  const statusCounts = { pending: 2, adjudicating: 0, 'changes-requested': 8, verified: 0, materializing: 0, completed: 0, blocked: 0 }
  const page = { statusCounts, currentRevisionCount: 2, papers: [fixedRoot, wholeRound].map(row => ({ ...row, status: 'changes-requested' })), nextCursor: null }
  assert.deepEqual(currentRevisionList.parse(page), page)
  assert.equal(currentRevisionList.safeParse({ ...page, currentRevisionCount: undefined }).success, false)
  assert.equal(currentRevisionList.safeParse({ ...page, currentRevisionCount: 0 }).success, false)
  assert.equal(currentRevisionList.safeParse({ ...page, papers: [wholeRound] }).success, false)
  assert.equal(currentRevisionList.safeParse({ ...page, papers: [], currentRevisionCount: 0 }).success, true)
})

test('both directories retain the public root count and the fixed review receipt', () => {
  const work = { id: 'abc', title: 'Article', sourceUrl: null, identityConfirmed: true, roundCount: 0, treeCount: 1,
    problemCounts: { unproved: 0, proved: 0, disproved: 0, unknown: 0 } }
  const list = { works: [work], total: 1, nextCursor: null }
  assert.deepEqual(paperWorks.parse(list), list)
  const hit = { ...work, matchedProblemCount: 0, matchedProblemIds: [], matchKind: 'all', missing: [], metadata: {} }
  assert.deepEqual(discoveredWorks.parse({ ...list, works: [hit], facets: {} }).works[0], hit)
  const tree = { id: '6b255177c8f55fc100df2112', treeId: '6b254e86469d6f21fd1aab6c', revision: 12, title: 'Article', status: 'pending' }
  const detail = { work, trees: [tree], problems: [], rounds: [], nextProblemCursor: null, nextRoundCursor: null }
  assert.deepEqual(paperWorkDetail.parse(detail), detail)
  assert.equal(submissionCount(work), 1)
  assert.deepEqual(submissionPage(detail).rows, [tree])
  assert.equal(submissionCount({ ...work, roundCount: 2 }), 3)
  assert.equal(submissionCount({ ...work, treeCount: undefined }), 0)
  assert.equal(paperWorks.safeParse({ ...list, works: [{ ...work, treeCount: -1 }] }).success, false)
})

test('merged pages resume both streams at the first incomplete boundary without losing or repeating receipts', t => {
  const work = { id: 'abc', title: 'Article', sourceUrl: null, identityConfirmed: true, roundCount: 41, treeCount: 24,
    problemCounts: { unproved: 0, proved: 0, disproved: 0, unknown: 0 } }
  const ids = Array.from({ length: 65 }, (_, i) => i.toString(16).padStart(24, '0'))
  const data = (after: string) => {
    const available = ids.filter(id => id > after)
    const rounds = available.filter(id => ids.indexOf(id) % 2 || ids.indexOf(id) >= 48)
    const trees = available.filter(id => !rounds.includes(id))
    return { work, problems: [], nextProblemCursor: null,
      rounds: rounds.slice(0, 20).map(id => ({ id, title: 'A', pointCount: 3, status: 'completed' })),
      trees: trees.slice(0, 20).map(id => ({ id, title: 'B', treeId: ids[0], revision: 12, status: 'pending' })),
      nextRoundCursor: rounds.length > 20 ? rounds[19] : null, nextTreeCursor: trees.length > 20 ? trees[19] : null }
  }
  const first = data('')
  const result = submissionPage(first)
  assert.equal(result.next, ids[38])
  const second = submissionPage(data(result.next))
  const last = submissionPage(data(second.next!))
  assert.equal(last.next, undefined)
  assert.deepEqual([...result.rows, ...second.rows, ...last.rows].map(r => r.id), ids)
  assert.deepEqual(submissionPage(data(ids[64])).rows, [])
  assert.equal(submissionCount(work), 65)
  const times = Array.from({ length: 1000 }, () => {
    const start = performance.now()
    submissionPage(first)
    return performance.now() - start
  }).sort((a, b) => a - b)
  t.diagnostic('40 public receipts, 1000 merges, P95 ms ' + times[949])
  assert.ok(times[949] < 16)
})

test('a failed page and a withdrawn edition do not become empty results', async t => {
  const path = '/api/v1/paper-works/key?roundCursor=a&treeCursor=a'
  const replies = [Response.json({ error: 'database_unavailable' }, { status: 503 }),
    Response.json({ ok: true }), Response.json({ error: 'not_found' }, { status: 404 })]
  const requests = t.mock.method(globalThis, 'fetch', async () => replies.shift()!)
  await assert.rejects(paperRequest(path, null), { status: 503 })
  assert.deepEqual(await paperRequest(path, null), { ok: true })
  const edition = path.split('?')[0] + '/trees/6b254e86469d6f21fd1aab6c/12'
  await assert.rejects(paperRequest(edition, null), { status: 404 })
  assert.deepEqual(requests.mock.calls.map(c => c.arguments[0]), [path, path, edition])
})

test('directory responses distinguish zero from missing evidence and missing counts', () => {
  const counts = { unproved: 0, proved: 1, disproved: 0, unknown: 2 }
  const work = { id: 'arxiv', title: 'Work', sourceUrl: null, identityConfirmed: false, roundCount: 0, problemCounts: counts }
  const list = { total: 1, works: [work], nextCursor: null }
  assert.deepEqual(paperWorks.parse(list), list)
  assert.equal(paperWorks.safeParse({ ...list, works: [{ ...work, problemCounts: { proved: 1 } }] }).success, false)
  assert.equal(countedPaperList.safeParse({ papers: [], nextCursor: null }).success, false)
  const statusCounts = { pending: 0, adjudicating: 0, 'changes-requested': 0, verified: 0, materializing: 0, completed: 0, blocked: 0 }
  assert.deepEqual(countedPaperList.parse({ papers: [], nextCursor: null, statusCounts }).statusCounts, statusCounts)
})

test('knowledge-graph fields decode when present and older replicas without them still parse', () => {
  const edgeCounts = { create: 0, local: 1, external: 10, derived: 4 }
  const summary = { id: 'round', title: 'A', status: 'completed', pointCount: 15, edgeCounts, contributor: 'abc12345def6789090ef', addressedCommentCount: 2 }
  assert.deepEqual(paperList.parse({ papers: [summary], nextCursor: null }).papers[0], summary)
  assert.equal(paperList.safeParse({ papers: [{ ...summary, edgeCounts: { ...edgeCounts, derived: -1 } }], nextCursor: null }).success, false)
  assert.equal(paperList.safeParse({ papers: [{ ...summary, edgeCounts: { create: 1 } }], nextCursor: null }).success, false)

  const counts = { unproved: 0, proved: 1, disproved: 0, unknown: 0 }
  const work = { id: 'arxiv.2401.01234', title: 'Work', sourceUrl: null, identityConfirmed: true, roundCount: 1, problemCounts: counts }
  const enriched = { ...work, edgeCounts, latestRoundId: 'round', contributor: 'abc12345def6789090ef', addressedCommentCount: 0 }
  assert.deepEqual(paperWorks.parse({ total: 1, works: [enriched], nextCursor: null }).works[0], enriched)
  const topology = { roundId: 'round', status: 'completed', contributor: 'abc12345def6789090ef', addressedCommentCount: 2, edges: [
    { locator: 'Thm 1', form: 'proved-in-source', kind: 'external', target: 'https://mathlib.example/thm1', externalEvidence: 'lean', leanDeclaration: 'Nat.foo' },
    { locator: 'Cor 1', form: 'proved-in-source', kind: 'derived', target: 'Thm 1' },
    { locator: 'Thm 2', form: 'conjecture', kind: 'local', problemId: 'L4H-A', problemTitle: 'T', problemStatus: 'proved' },
  ] }
  const detail = { work: enriched, problems: [], rounds: [summary], nextProblemCursor: null, nextRoundCursor: null }
  assert.deepEqual(paperWorkDetail.parse({ ...detail, topology }), { ...detail, topology })
  assert.deepEqual(paperWorkDetail.parse({ ...detail, work }), { ...detail, work })
  for (const edge of [{ ...topology.edges[0], kind: 'uncertain' }, { ...topology.edges[2], problemStatus: 'settled' }, { ...topology.edges[0], form: 'lemma' }]) {
    assert.equal(paperWorkDetail.safeParse({ ...detail, topology: { ...topology, edges: [edge] } }).success, false)
  }
})

test('paper links require matching evidence before labelling a named Lean declaration', () => {
  const link = { kind: 'external', reason: 'r', searchEvidence: 'e', target: 'https://example.org/target' }
  const point = { form: 'other', locator: 'I', quote: 'q', statement: 's' }
  const read = (fields: object) => paperDetail.parse({ ...paper, points: [{ ...point, disposition: { ...link, ...fields } }] }).points[0].disposition
  assert.deepEqual(externalSource(read({ externalEvidence: 'lean', leanDeclaration: 'Nat.foo' })), { type: 'lean', declaration: 'Nat.foo' })
  assert.deepEqual(externalSource(read({ externalEvidence: 'legacy-lean' })), { type: 'legacy-lean' })
  assert.deepEqual(externalSource(read({ externalEvidence: 'reference', leanDeclaration: 'Nat.foo' })), { type: 'reference' })
  assert.deepEqual(externalSource(read({ leanDeclaration: 'Nat.foo' })), { type: 'unknown' })
  assert.deepEqual(externalSource(read({ externalEvidence: 'lean' })), { type: 'unknown' })
})

test('a public revision follows the first version of this edition, including a newer review', () => {
  const current = { ...paper, isOwner: false, canProposeRevision: true, canComment: true }
  assert.equal(publicRevision(current, undefined), 'loading')
  assert.equal(publicRevision(current, null), 'unknown')
  assert.equal(publicRevision(current, current), 'current')
  assert.equal(publicRevision(current, { ...current, status: 'superseded' }), 'unknown')
  for (const status of ['pending', 'changes-requested', 'completed']) {
    const newer = { ...current, status, id: 'newer' }
    assert.equal(publicRevision(current, newer), 'newer')
  }
})

test('public eligibility is an exact credential-free root or whole-round check and fails closed', async t => {
  const signal = new AbortController().signal
  const status = 'changes-requested'
  const root = { ...fixedRoot, status }
  const whole = { ...wholeRound, status }
  const tree = { workId: root.workId, treeId: root.treeId, revision: root.revision }
  let response: unknown = { papers: [root], nextCursor: null }
  let httpStatus = 200
  const calls: string[] = []
  t.mock.method(globalThis, 'fetch', async (path: string, options: RequestInit) => {
    assert.equal(options.cache, 'no-store')
    assert.equal(options.credentials, 'omit')
    assert.equal(options.signal, signal)
    calls.push(path)
    return Response.json(response, { status: httpStatus })
  })
  for (const bad of ['', 'x', root.id + '&before=other']) await assert.rejects(readCurrentRevision(bad, signal, tree))
  assert.deepEqual(calls, [])
  const read = () => readCurrentRevision(root.id, signal, tree)
  assert.deepEqual(await read(), root)
  response = { papers: [whole], nextCursor: null }
  assert.deepEqual(await readCurrentRevision(whole.id, signal), whole)
  assert.deepEqual(calls, [root.id, whole.id].map(id => '/api/v1/papers?status=changes-requested&revisionView=current&roundId=' + id))
  response = { papers: [], nextCursor: null }
  assert.equal(await read(), null)
  for (const row of [fixedRoot, whole, { ...root, id: whole.id }, { ...root, revision: root.revision + 1 },
    { ...root, workId: 'elsewhere' }, { ...root, treeId: whole.id }, { ...whole, id: root.id }]) {
    response = { papers: [row], nextCursor: null }
    await assert.rejects(read())
  }
  for (const bad of [{ papers: [root, whole], nextCursor: null }, { papers: [root], nextCursor: root.id }, {}]) {
    response = bad
    await assert.rejects(read())
  }
  response = { papers: [root], nextCursor: null }
  await assert.rejects(readCurrentRevision(root.id, signal))
  for (httpStatus of [401, 403, 404, 429, 500]) await assert.rejects(read(), { status: httpStatus })
})

test('private returns and old author-only revisions retain their own workflow', () => {
  assert.equal(publicRevision(paper, paper), undefined)
  assert.equal(publicRevision({ ...paper, canComment: true, canProposeRevision: false }, paper), undefined)
  for (const status of ['returned', 'withdrawn', 'blocked', 'pending', 'adjudicating', 'superseded']) {
    assert.equal(publicRevision({ ...paper, status, canProposeRevision: true, canComment: true }, paper), undefined)
  }
})

test('unresolved points keep source numbers, labels and evidence even with no objections', () => {
  const point = { locator: 'A', statement: '', quote: '', form: 'other' as const }
  const disposition = { kind: 'uncertain' as const, reason: 'missing scope', searchEvidence: '' }
  assert.deepEqual(unresolvedPoints([point, { ...point, disposition, locatorLabel: 'B' },
    { ...point, disposition: { ...disposition, kind: 'external' } }, { ...point, disposition }]), [
    { number: 2, label: 'B', reason: 'missing scope' },
    { number: 4, label: 'A', reason: 'missing scope' },
  ])
  assert.deepEqual(unresolvedPoints([]), [])
})
