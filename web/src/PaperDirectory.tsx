import { useEffect, useState, type ReactNode } from 'react'
import { ArrowRight, ArrowUpRight, BookOpenText, ChevronRight, Search } from 'lucide-react'
import type { ZodType } from 'zod'
import { paperHref, roundStatuses, workProblemStatuses, type PaperDirectoryRoute } from './paperRoutes'
import { countedPaperList, paperRequest, paperWorkDetail, paperWorks } from './papers'
import { PaperStatus } from './PaperProgress'
import { problemHref } from './problems'
import type { Locale } from './locale'

type Props = { locale: Locale; copy: Record<string, string> }
type Round = { id: string; title: string; status: string; pointCount: number }
type Route<V extends PaperDirectoryRoute['view']> = Extract<PaperDirectoryRoute, { view: V }>

function directoryHref(locale: Locale, directory: PaperDirectoryRoute) {
  return paperHref(locale, { directory })
}

function PublicPage<T>({ path, schema, copy, children }: {
  path: string; schema: ZodType<T>; copy: Props['copy']; children: (data: T) => ReactNode
}) {
  const [result, setResult] = useState<{ data: T } | { error: string }>()
  const [attempt, setAttempt] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    setResult(undefined)
    paperRequest(path, null, { signal: controller.signal }).then(data => {
      if (!controller.signal.aborted) setResult({ data: schema.parse(data) })
    }).catch(error => {
      if (!controller.signal.aborted) setResult({ error: error instanceof Error ? error.message : '' })
    })
    return () => controller.abort()
  }, [path, schema, attempt])
  if (!result) return <p role="status">{copy.loading}</p>
  if ('error' in result) return <p role="alert">{result.error === 'not_found' ? copy.workUnavailable : copy.unavailable}{' '}
    <button className="secondary-button" onClick={() => setAttempt(n => n + 1)}>{copy.retry}</button></p>
  return children(result.data)
}

export function RoundRows({ rounds, locale, copy, mine = false }: Props & { rounds: Round[]; mine?: boolean }) {
  return <ul className="paper-list">{rounds.map(row => <li key={row.id}>
    <a className="paper-record" href={paperHref(locale, { id: row.id, mine })}
      aria-labelledby={'paper-title-' + row.id} aria-describedby={'paper-meta-' + row.id}>
      <BookOpenText className="paper-record-icon" aria-hidden="true" size={23} />
      <span className="paper-record-text">
        <span className="paper-record-title" id={'paper-title-' + row.id}>{row.title}</span>
        <span className="paper-record-meta" id={'paper-meta-' + row.id}><PaperStatus status={row.status} copy={copy} />
          <span>{row.pointCount} {row.pointCount === 1 ? copy.point : copy.points}</span>
        </span>
      </span>
      <ArrowUpRight size={19} aria-hidden="true" />
    </a>
  </li>)}</ul>
}

function PageLinks({ first, next, copy }: { first?: string; next?: string; copy: Props['copy'] }) {
  return <div className="directory-pager">{first && <a href={first}>{copy.firstPage}</a>}
    {next && <a href={next}>{copy.nextPage} <ArrowRight size={16} aria-hidden="true" /></a>}
  </div>
}

export function WorkCatalog({ route, locale, copy }: Props & { route: Route<'works'> }) {
  const params = new URLSearchParams({ locale })
  if (route.q) params.set('q', route.q)
  if (route.cursor) params.set('cursor', route.cursor)
  return <>
    <form className="work-search" role="search" action={paperHref(locale, {})}>
      <label htmlFor="work-query">{copy.searchWorks}</label>
      <div className="work-search-field"><Search aria-hidden="true" size={19} />
        <input key={route.q} type="search" id="work-query" name="q" defaultValue={route.q} placeholder={copy.searchHint} />
        <button type="submit" className="primary-button">{copy.searchButton}</button>
      </div>
    </form>
    <PublicPage key={params.toString()} path={'/api/v1/paper-works?' + params} schema={paperWorks} copy={copy}>{data => <>
      <div className="work-results-heading">
        <p role="status">{copy.workTotal.replace('{count}', data.total.toLocaleString(locale))}</p>
        {route.q && <a href={paperHref(locale, {})}>{copy.clearSearch}</a>}
      </div>
      {!data.works.length && <p className="work-empty">{route.q ? copy.noWorks : copy.empty}</p>}
      <ul className="work-list">{data.works.map(work => {
        const directory = { view: 'work', workId: work.id } as const
        const count = Object.values(work.problemCounts).reduce((sum, n) => sum + n, 0)
        return <li key={work.id}>
          <div className="work-citation">
            <a className="work-title" id={'work-' + work.id} href={directoryHref(locale, directory)}>{work.title}</a>
            <div className="paper-record-meta">
              <span>{copy.problemTotal.replace('{count}', String(count))}</span>
              <span>{work.roundCount ? copy.roundTotal.replace('{count}', String(work.roundCount)) : copy.noInventory}</span>
              {!work.identityConfirmed && <span className="work-unconfirmed">{copy.sourceUnconfirmed}</span>}
            </div>
          </div>
          {count > 0 && <div className="work-evidence">{workProblemStatuses.filter(status => work.problemCounts[status] > 0).map(status => {
            const labelId = work.id + '-' + status
            return <a key={status} href={directoryHref(locale, { ...directory, status })}
              aria-labelledby={labelId + ' work-' + work.id}>
              <span id={labelId}><strong>{work.problemCounts[status]}</strong> {copy['proof-' + status]}</span>
              <ChevronRight size={15} aria-hidden="true" />
            </a>
          })}</div>}
        </li>
      })}</ul>
      <PageLinks first={route.cursor && directoryHref(locale, { ...route, cursor: undefined })}
        next={data.nextCursor ? directoryHref(locale, { ...route, cursor: data.nextCursor }) : undefined} copy={copy} />
    </>}</PublicPage>
  </>
}

export function RoundCatalog({ route, locale, copy }: Props & { route: Route<'rounds'> }) {
  const params = new URLSearchParams({ includeCounts: 'true' })
  if (route.status) params.set('status', route.status)
  if (route.before) params.set('before', route.before)
  return <PublicPage key={params.toString()} path={'/api/v1/papers?' + params} schema={countedPaperList} copy={copy}>{data => <>
    <nav className="directory-filters" aria-label={copy.roundStatusFilter}>
      <a aria-current={!route.status ? 'page' : undefined} href={directoryHref(locale, { view: 'rounds' })}>{copy.allRounds} <b>{Object.values(data.statusCounts).reduce((sum, n) => sum + n, 0)}</b></a>
      {roundStatuses.map(status => <a key={status} aria-current={route.status === status ? 'page' : undefined}
        href={directoryHref(locale, { view: 'rounds', status })}>{copy[status]} <b>{data.statusCounts[status]}</b></a>)}
    </nav>
    {data.papers.length ? <RoundRows rounds={data.papers} locale={locale} copy={copy} /> : <p>{copy.noRounds}</p>}
    <PageLinks first={route.before && directoryHref(locale, { ...route, before: undefined })}
      next={data.nextCursor ? directoryHref(locale, { ...route, before: data.nextCursor }) : undefined} copy={copy} />
  </>}</PublicPage>
}

export function WorkDetail({ route, locale, copy }: Props & { route: Route<'work'> }) {
  const params = new URLSearchParams({ locale })
  if (route.status) params.set('status', route.status)
  if (route.problemCursor) params.set('problemCursor', route.problemCursor)
  if (route.roundCursor) params.set('roundCursor', route.roundCursor)
  const path = '/api/v1/paper-works/' + encodeURIComponent(route.workId) + '?' + params
  return <>
    <a className="back-link" href={paperHref(locale, {})}>← {copy.heading}</a>
    <PublicPage key={path} path={path} schema={paperWorkDetail} copy={copy}>{data => <>
      <h1>{data.work.title}</h1>
      {!data.work.identityConfirmed && <p>{copy.sourceUnconfirmed}</p>}
      {data.work.sourceUrl && <a href={data.work.sourceUrl} target="_blank" rel="noopener noreferrer">{copy.original} ↗</a>}
      <section className="paper-records"><h2>{copy.relatedProblems}</h2>
        <nav className="directory-filters" aria-label={copy.relatedProblems}>
          <a aria-current={!route.status ? 'page' : undefined} href={directoryHref(locale, { ...route, status: undefined, problemCursor: undefined })}>{copy.allProblems}</a>
          {workProblemStatuses.map(status => <a key={status} aria-current={route.status === status ? 'page' : undefined}
            href={directoryHref(locale, { ...route, status, problemCursor: undefined })}>{copy['proof-' + status]} <b>{data.work.problemCounts[status]}</b></a>)}
        </nav>
        {data.problems.length ? <ul>{data.problems.map(problem => <li key={problem.problemId}>
          <a href={problemHref(locale, problem.problemId)}>{problem.title}</a> · {copy['proof-' + problem.status]}
          <p>{problem.sourceUrl ? <a href={problem.sourceUrl} target="_blank" rel="noopener noreferrer">{problem.locator || copy.original} ↗</a> : problem.locator}</p>
        </li>)}</ul> : <p>{copy.noProblems}</p>}
        <PageLinks first={route.problemCursor && directoryHref(locale, { ...route, problemCursor: undefined })}
          next={data.nextProblemCursor ? directoryHref(locale, { ...route, problemCursor: data.nextProblemCursor }) : undefined} copy={copy} />
      </section>
      <section><h2>{copy.publicRounds}</h2>
        {data.rounds.length ? <RoundRows rounds={data.rounds} locale={locale} copy={copy} /> : <p>{copy.noInventory}</p>}
        <PageLinks first={route.roundCursor && directoryHref(locale, { ...route, roundCursor: undefined })}
          next={data.nextRoundCursor ? directoryHref(locale, { ...route, roundCursor: data.nextRoundCursor }) : undefined} copy={copy} />
      </section>
    </>}</PublicPage>
  </>
}
