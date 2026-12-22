import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ArrowUpRight, CalendarClock, CircleDot, Filter, RotateCcw, Search, ShieldQuestion } from 'lucide-react'
import type { Locale } from './locale'
import { contributorHref, formatEventTime } from './locale'
import { paperRequest } from './papers'
import { readProblem, type ProblemDetail } from './problems'
import { discoveredWorks, type DiscoveryList, type DiscoveryWork } from './paperDiscoveryModel'
import { paperHref } from './paperRoutes'
import { atlasPoint, atlasProblemTotal } from './paperAtlasModel'
import './knowledgeAtlas.css'

type Copy = Record<string, string>
type LoadState = { data?: DiscoveryList; error?: string; received?: Date; loadingMore?: boolean }
const statuses = ['all', 'proved', 'disproved', 'unproved', 'unknown'] as const
type Status = typeof statuses[number]

function workTitle(work: DiscoveryWork) { return work.metadata?.title?.trim() || work.title }
function statusCount(work: DiscoveryWork, status: Exclude<Status, 'all'>) { return work.problemCounts[status] ?? 0 }
function workDomains(work: DiscoveryWork) { return [...(work.metadata?.categories ?? []), ...(work.metadata?.subjects ?? [])].filter(Boolean).slice(0, 3) }
function observed(copy: Copy, locale: Locale, value?: string | null) {
  const text = formatEventTime(locale, value)
  return text ? <time dateTime={value!}>{text}</time> : <span>{copy.atlasUnknown}</span>
}

export function KnowledgeAtlas({ locale, copy }: { locale: Locale; copy: Copy }) {
  const [state, setState] = useState<LoadState>({})
  const [attempt, setAttempt] = useState(0)
  const [query, setQuery] = useState('')
  const [status, setStatus] = useState<Status>('all')
  const [selectedId, setSelectedId] = useState<string>()
  const [problemEvidence, setProblemEvidence] = useState<ProblemDetail>()
  const [loadingMore, setLoadingMore] = useState(false)
  const [columns, setColumns] = useState(() => typeof window === 'undefined' ? 6 : window.innerWidth <= 560 ? 3 : window.innerWidth <= 800 ? 4 : 6)
  const latestQuery = useRef('')
  useEffect(() => {
    const resize = () => setColumns(window.innerWidth <= 560 ? 3 : window.innerWidth <= 800 ? 4 : 6)
    window.addEventListener('resize', resize)
    return () => window.removeEventListener('resize', resize)
  }, [])
  const queryUrl = useCallback((cursor?: string) => {
    const params = new URLSearchParams({ locale })
    params.set('dateField', 'progressAt')
    if (query.trim()) params.set('q', query.trim())
    if (status !== 'all') params.set('problemStatus', status)
    if (cursor) params.set('cursor', cursor)
    return '/api/v1/paper-discovery?' + params
  }, [locale, query, status])
  useEffect(() => {
    const controller = new AbortController()
    const requestUrl = queryUrl()
    latestQuery.current = requestUrl
    const timer = window.setTimeout(() => {
      paperRequest(requestUrl, null, { signal: controller.signal })
        .then(body => discoveredWorks.parse(body))
        .then(data => { if (!controller.signal.aborted) setState({ data, received: new Date() }) })
        .catch(error => { if (!controller.signal.aborted) setState({ error: error instanceof Error ? error.message : '' }) })
    }, query.trim() ? 300 : 0)
    return () => { window.clearTimeout(timer); controller.abort() }
  }, [attempt, queryUrl])
  const works = state.data?.works ?? []
  const visible = useMemo(() => {
    return works.filter(work => status === 'all' || statusCount(work, status) > 0)
  }, [status, works])
  const selected = visible.find(work => work.id === selectedId) ?? visible[0]
  const atlasHref = (work: DiscoveryWork) => paperHref(locale, { directory: { view: 'work', workId: work.id, discovery: '' } })
  const reset = () => { setQuery(''); setStatus('all'); setSelectedId(undefined) }
  useEffect(() => {
    const problemId = selected?.matchedProblemIds[0]
    if (!problemId) { setProblemEvidence(undefined); return }
    const controller = new AbortController()
    setProblemEvidence(undefined)
    readProblem(locale, problemId, controller.signal).then(problem => {
      if (!controller.signal.aborted) setProblemEvidence(problem)
    }).catch(() => { if (!controller.signal.aborted) setProblemEvidence(undefined) })
    return () => controller.abort()
  }, [locale, selected?.id, selected?.matchedProblemIds])
  async function loadMore() {
    const cursor = state.data?.nextCursor
    if (!cursor || loadingMore) return
    const requestUrl = queryUrl(cursor)
    const baseUrl = queryUrl()
    if (latestQuery.current !== baseUrl) return
    setLoadingMore(true)
    try {
      const data = discoveredWorks.parse(await paperRequest(requestUrl, null, {}))
      if (latestQuery.current !== baseUrl) return
      setState(current => current.data ? { ...current, data: { ...data, works: [...current.data.works, ...data.works] }, received: new Date() } : { data, received: new Date() })
    } catch (error) {
      setState(current => ({ ...current, error: error instanceof Error ? error.message : '' }))
    } finally { setLoadingMore(false) }
  }
  return <section className="knowledge-atlas" aria-labelledby="knowledge-atlas-title">
    <header className="knowledge-atlas-intro"><div><p className="knowledge-atlas-kicker"><CircleDot size={15} aria-hidden="true" />{copy.atlasEyebrow}</p><h2 id="knowledge-atlas-title">{copy.atlasTitle}</h2></div><p>{copy.atlasLead}</p></header>
    <div className="knowledge-atlas-controls" role="group" aria-label={copy.atlasFilterLabel}>
      <label className="knowledge-atlas-search"><Search size={17} aria-hidden="true" /><span className="sr-only">{copy.atlasSearch}</span><input name="atlas-query" autoComplete="off" value={query} onChange={event => setQuery(event.target.value)} placeholder={copy.atlasSearchHint} type="search" /></label>
      <div className="knowledge-atlas-statuses" role="group" aria-label={copy.atlasStatusLabel}>{statuses.map(option => <button key={option} type="button" aria-pressed={status === option} data-status={option} onClick={() => setStatus(option)}>{copy['atlasStatus-' + option]}</button>)}</div>
      {(query || status !== 'all') && <button type="button" className="knowledge-atlas-reset" onClick={reset}><RotateCcw size={15} aria-hidden="true" />{copy.atlasReset}</button>}
    </div>
    {state.error ? <div className="knowledge-atlas-state" role="alert"><ShieldQuestion size={20} aria-hidden="true" /><p>{copy.atlasError} <button type="button" onClick={() => setAttempt(value => value + 1)}>{copy.retry}</button></p></div>
      : !state.data ? <p className="knowledge-atlas-state" role="status">{copy.atlasLoading}</p>
      : <><div className="knowledge-atlas-meta"><span><Filter size={15} aria-hidden="true" />{copy.atlasShowing.replace('{count}', String(visible.length)).replace('{total}', String(state.data.total))}</span><span>{copy.atlasNoCrossEdges}</span></div>
        {visible.length === 0 ? <div className="knowledge-atlas-state" role="status"><p>{copy.atlasEmpty}</p><button type="button" onClick={reset}>{copy.atlasReset}</button></div> : <div className="knowledge-atlas-layout">
          <div className="knowledge-atlas-canvas" role="group" aria-label={copy.atlasCanvasLabel} style={{ '--atlas-rows': Math.ceil(visible.length / columns) } as React.CSSProperties}><div className="knowledge-atlas-grid" aria-hidden="true" /><ol className="knowledge-atlas-points">{visible.map((work, index) => {
            const { x, y } = atlasPoint(index, columns, Math.ceil(visible.length / columns)), active = work.id === selected?.id
            return <li key={work.id} style={{ '--atlas-x': x + '%', '--atlas-y': y + '%' } as React.CSSProperties}><button type="button" className="knowledge-atlas-point" data-active={active || undefined} onClick={() => setSelectedId(work.id)} aria-pressed={active}><span className="knowledge-atlas-point-dot" aria-hidden="true" /><span className="knowledge-atlas-point-text">{workTitle(work)}</span><span className="knowledge-atlas-point-count">{atlasProblemTotal(work)} {copy.atlasProblemUnit}</span></button></li>
          })}</ol><p className="knowledge-atlas-canvas-note"><ShieldQuestion size={14} aria-hidden="true" />{copy.atlasPositionNote}</p></div>
          {selected && <aside className="knowledge-atlas-inspector" aria-live="polite" aria-labelledby="knowledge-atlas-inspector-title"><p className="knowledge-atlas-inspector-label">{copy.atlasInspector}</p><h3 id="knowledge-atlas-inspector-title">{workTitle(selected)}</h3><p className="knowledge-atlas-unknown"><ShieldQuestion size={15} aria-hidden="true" />{copy.atlasCrossWorkUnknown}</p><dl><div><dt>{copy.atlasDomainLabel}</dt><dd>{workDomains(selected).length ? workDomains(selected).join(' · ') : copy.atlasUnknown}</dd></div><div><dt>{copy.atlasIdentity}</dt><dd>{selected.identityConfirmed ? copy.atlasIdentityConfirmed : copy.atlasIdentityUnconfirmed}</dd></div><div><dt>{copy.atlasProblems}</dt><dd>{atlasProblemTotal(selected).toLocaleString(locale)}</dd></div><div><dt>{copy.atlasProofState}</dt><dd>{(['proved', 'disproved', 'unproved', 'unknown'] as const).map(key => selected.problemCounts[key] > 0 && <span className="knowledge-atlas-stat" data-status={key} key={key}>{copy['atlasStatus-' + key]} {selected.problemCounts[key]}</span>)}</dd></div><div><dt>{copy.atlasCollected}</dt><dd>{observed(copy, locale, selected.collectedAt)}</dd></div><div><dt>{copy.atlasProgress}</dt><dd>{observed(copy, locale, selected.progressAt)}</dd></div>{problemEvidence?.inscription?.author && <div><dt>{copy.atlasSolver.replace('{problem}', problemEvidence.problemId)}</dt><dd><a href={contributorHref(locale, problemEvidence.inscription.author.githubId)}>{problemEvidence.inscription.author.login}</a></dd></div>}{problemEvidence?.inscription?.verifiedAt && <div><dt>{copy.atlasVerified.replace('{problem}', problemEvidence.problemId)}</dt><dd>{observed(copy, locale, problemEvidence.inscription.verifiedAt)}</dd></div>}</dl>{selected.matchedProblemIds.length > 0 && <div className="knowledge-atlas-matches"><h4>{copy.atlasMatchedProblems}</h4><ul>{selected.matchedProblemIds.slice(0, 4).map(problemId => <li key={problemId}><a href={'/' + locale + '/problems/' + encodeURIComponent(problemId)}>{problemId}</a></li>)}</ul></div>}<a className="knowledge-atlas-open" href={atlasHref(selected)}>{copy.atlasOpenWork}<ArrowUpRight size={16} aria-hidden="true" /></a></aside>}
        </div>}
        {state.data.nextCursor && <button className="knowledge-atlas-more" type="button" onClick={loadMore} disabled={loadingMore}>{loadingMore ? copy.atlasLoadingMore : copy.atlasLoadMore}</button>}
        {state.received && <p className="knowledge-atlas-received"><CalendarClock size={14} aria-hidden="true" />{copy.atlasReceived} {observed(copy, locale, state.received.toISOString())}</p>}
      </>}
  </section>
}
