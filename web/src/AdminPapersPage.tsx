import { useEffect, useState } from 'react'
import { ArrowLeft, ArrowUpRight, RefreshCw } from 'lucide-react'
import type { z } from 'zod'
import { overviewQuery, overviewSchema, presenceSchema, readAdminSample } from './adminPapers'
import { formatEventTime, navigateTo, pageHref, type Locale } from './locale'
import { messages } from './messages'
import enPapers from './messages/en/papers.json'
import zhPapers from './messages/zh/papers.json'
import { paperHref } from './paperRoutes'
import { paperProgress, workflowStatuses } from './papers'
import { PaperStatus } from './PaperProgress'
import type { BrowserAccount } from './useBrowserAccount'
import './adminPapers.css'

type Copy = Record<string, string>
type Sample<T> = { data?: T; loading: boolean; failed: boolean; lastSample?: string }
type AccessError = (code: string) => void

function useAdminSample<T extends { observedAt: string }>(path: string, schema: z.ZodType<T>, subject: string, onAccessError: AccessError, live = false) {
  const [sample, setSample] = useState<Sample<T>>({ loading: true, failed: false })
  const [attempt, setAttempt] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    let timer: number | undefined
    async function read() {
      setSample(previous => ({ ...previous, loading: true }))
      try {
        const data = await readAdminSample(path, schema, subject, controller.signal)
        if (!controller.signal.aborted) setSample({ data, lastSample: data.observedAt, loading: false, failed: false })
      } catch (error) {
        if (controller.signal.aborted) return
        const code = error instanceof Error ? error.message : ''
        if (['denied', 'signedOut', 'accountChanged'].includes(code)) {
          onAccessError(code)
          return
        }
        setSample(previous => ({ lastSample: previous.lastSample, loading: false, failed: true }))
      }
      if (live && !controller.signal.aborted) timer = window.setTimeout(() => {
        if (document.visibilityState === 'visible') void read()
      }, 30_000)
    }
    void read()
    return () => { controller.abort(); window.clearTimeout(timer) }
  }, [path, schema, subject, attempt, live, onAccessError])
  return { ...sample, retry: () => setAttempt(n => n + 1) }
}

function ObservedAt({ value, locale, copy }: { value?: string; locale: Locale; copy: Copy }) {
  if (!value) return null
  const label = new Date(value).toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'long' })
  return <p className="admin-sampled">{copy.sampled} <time dateTime={value}>{label}</time></p>
}

function Reload({ busy, action, copy }: { busy: boolean; action: () => void; copy: Copy }) {
  return <button type="button" className="secondary-button" disabled={busy} onClick={action}>
    <RefreshCw size={15} aria-hidden="true" />{copy.refresh}</button>
}

function Presence({ locale, subject, onAccessError }: { locale: Locale; subject: string; onAccessError: AccessError }) {
  const copy = messages(locale, 'adminPapers')
  const sample = useAdminSample('/api/v1/admin/presence', presenceSchema, subject, onAccessError, true)
  return <section className="admin-presence" aria-labelledby="admin-presence-heading">
    <div className="admin-panel-heading"><h2 id="admin-presence-heading">{copy.active}</h2>
      <Reload busy={sample.loading} action={sample.retry} copy={copy} /></div>
    {sample.data ? <><strong className="admin-active-number">{sample.data.activeAccounts.toLocaleString(locale)}</strong>
      <p>{copy.activeDefinition.replace('{seconds}', String(sample.data.windowSeconds))}</p></>
      : <p role="status">{sample.failed ? copy.presenceUnavailable : copy.loading}</p>}
    <ObservedAt value={sample.lastSample} locale={locale} copy={copy} />
  </section>
}

function Rounds({ locale, subject, status, before, onAccessError }: {
  locale: Locale; subject: string; status: string | null; before: string | null; onAccessError: AccessError
}) {
  const copy = messages(locale, 'adminPapers')
  const paperCopy: Copy = locale === 'zh' ? zhPapers : enPapers
  const href = pageHref(locale, 'admin/papers')
  const sample = useAdminSample('/api/v1/admin/papers/overview' + overviewQuery(status, before), overviewSchema, subject, onAccessError)
  const data = sample.data
  const statusLabel = (raw: string) => paperProgress(raw).status === 'unknown' ? raw : paperCopy[raw]
  const statuses = [...new Set([...workflowStatuses, ...Object.keys(data?.statusCounts ?? {}), ...(status ? [status] : [])])]
  return <section className="admin-rounds" aria-labelledby="admin-rounds-heading">
    <div className="admin-panel-heading"><h2 id="admin-rounds-heading">{copy.rounds}</h2>
      <Reload busy={sample.loading} action={sample.retry} copy={copy} /></div>
    {!data ? <><p role="status">{sample.failed ? copy.roundsUnavailable : copy.loading}</p>
      {sample.failed && (before || status) && <a className="back-link" href={href}>{copy.allRounds}</a>}</> : <>
      <p className="admin-round-total"><span><strong>{data.submittedWorks.toLocaleString(locale)}</strong> {copy.workUnit}</span>
        <span><strong>{data.totalRounds.toLocaleString(locale)}</strong> {copy.roundUnit}</span></p>
      <ObservedAt value={data.observedAt} locale={locale} copy={copy} />
      <nav className="admin-state-filter" aria-label={copy.filter}>
        <a href={href} aria-current={!status ? 'true' : undefined}>{copy.allRounds}</a>
        {statuses.map(value => <a key={value}
          href={href + overviewQuery(value, null)} aria-current={value === status ? 'true' : undefined}>
          {statusLabel(value)} <strong>{(data.statusCounts[value] ?? 0).toLocaleString(locale)}</strong></a>)}
      </nav>
      <label className="admin-mobile-filter">{copy.filter}
        <select value={status ?? ''} onChange={event => navigateTo(href + overviewQuery(event.target.value, null))}>
          <option value="">{copy.allRounds} ({data.totalRounds.toLocaleString(locale)})</option>
          {statuses.map(value => <option key={value} value={value}>{statusLabel(value)} ({(data.statusCounts[value] ?? 0).toLocaleString(locale)})</option>)}
        </select>
      </label>
      <h3>{status ? statusLabel(status) : copy.allRounds}</h3>
      {data.papers.length === 0 ? <p>{copy.emptyRounds}</p> : <ol className="admin-round-list" role="list">
        {data.papers.map(row => <li key={row.id}>
          <div className="admin-round-title"><h4>{row.publicDetail
            ? <a href={paperHref(locale, { id: row.id })}>{row.title} <ArrowUpRight size={15} aria-hidden="true" /></a>
            : row.title}</h4><PaperStatus status={row.status} copy={paperCopy} /></div>
          <div className="admin-round-meta"><span>{copy.roundId} <code>{row.id}</code></span>
            <time dateTime={row.submittedAt}>{formatEventTime(locale, row.submittedAt)}</time>
            <span>{row.receiptCount === null
              ? copy.noReceipts.replace('{total}', String(row.pointCount))
              : copy.receipts.replace('{done}', String(row.receiptCount)).replace('{total}', String(row.pointCount))}</span></div>
          {(row.blockedReason || row.blockedLocator) && <p className="admin-blocked">
            <strong>{copy.blocked}</strong> {[row.blockedLocator, row.blockedReason].filter(Boolean).join(' · ')}</p>}
        </li>)}
      </ol>}
      <nav className="admin-page-links" aria-label={copy.pagination}>
        {before && <a href={href + overviewQuery(status, null)}>{copy.firstPage}</a>}
        {data.nextCursor && <a href={href + overviewQuery(status, data.nextCursor)}>{copy.nextPage}</a>}
      </nav>
    </>}
  </section>
}

function Dashboard({ locale, subject, refreshAccount }: { locale: Locale; subject: string; refreshAccount: () => void }) {
  const [error, setError] = useState('')
  const copy = messages(locale, 'adminPapers')
  const query = new URLSearchParams(location.search)
  if (error) return <div className="permission-state"><p role="alert">{copy[error]}</p>
    <button type="button" className="secondary-button" onClick={refreshAccount}>{copy.checkAccount}</button></div>
  return <div className="admin-overview-grid">
    <Presence locale={locale} subject={subject} onAccessError={setError} />
    <Rounds key={location.search} locale={locale} subject={subject} status={query.get('status')} before={query.get('before')} onAccessError={setError} />
  </div>
}

export default function AdminPapersPage({ locale, account }: { locale: Locale; account: BrowserAccount }) {
  const copy = messages(locale, 'adminPapers')
  const accountCopy = messages(locale, 'account')
  const subject = account.session?.user?.subject
  return <main className="shell admin-papers">
    <a className="back-link" href={pageHref(locale, 'account')}><ArrowLeft size={15} aria-hidden="true" />{accountCopy.title}</a>
    <header className="admin-overview-heading"><h1 id="admin-papers-heading" tabIndex={-1}>{copy.title}</h1>
      <a className="back-link" href={paperHref(locale, { directory: { view: 'works' } })}>{copy.works} <ArrowUpRight size={16} aria-hidden="true" /></a></header>
    {account.error ? <div className="permission-state"><p role="alert">{accountCopy[account.error]}</p>
      <button type="button" className="secondary-button" onClick={account.refresh}>{accountCopy.check}</button></div>
      : !account.session || account.checkingSession || account.leaving ? <p role="status">{accountCopy.checking}</p>
      : subject ? <Dashboard key={subject} locale={locale} subject={subject} refreshAccount={account.refresh} />
      : <p>{copy.signedOut} <a className="back-link" href={pageHref(locale, 'account')}>{accountCopy.title}</a></p>}
  </main>
}
