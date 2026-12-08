import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { expectedSubjectHeader } from './account'
import { navigateTo, pageHref } from './locale'
import type { Locale } from './locale'
import { messages } from './messages'
import './papers.css'

const forms = ['proved-in-source', 'conjecture', 'open-question', 'definition', 'other'] as const
type Point = { locator: string; quote: string; statement: string; form: typeof forms[number] }
type Summary = { id: string; title: string; status: string; pointCount: number }
type Paper = Summary & { sourceUrl: string; sourceSha256: string; points: Point[]; moderationReason?: string;
  feedback?: { coverage: string; checks: { locator: string; faithful: boolean; evidence: string }[] }[] }
type Page = { papers: Summary[]; nextCursor: string | null; credits?: number; pendingLimit?: number }
type Copy = Record<string, string>

const freshPoint = (): Point => ({ locator: '', quote: '', statement: '', form: 'proved-in-source' })
const paperHref = (locale: Locale, id: string) => pageHref(locale, 'papers') + '?id=' + encodeURIComponent(id)

async function request<T>(path: string, subject: string | null, options: RequestInit = {}): Promise<T> {
  const response = await fetch(path, { ...options, headers: { Accept: 'application/json',
    ...(subject ? expectedSubjectHeader(subject) : {}), ...(options.body ? { 'Content-Type': 'application/json' } : {}) } })
  const data = await response.json().catch(() => ({}))
  if (!response.ok) throw new Error(data.error ?? 'unavailable')
  return data as T
}

function SubmitInventory({ locale, copy, subject }: { locale: Locale; copy: Copy; subject: string }) {
  const [points, setPoints] = useState([freshPoint()])
  const [sending, setSending] = useState(false)
  const [error, setError] = useState('')
  function change(index: number, patch: Partial<Point>) {
    setPoints(rows => rows.map((row, i) => i === index ? { ...row, ...patch } : row))
  }
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const fields = new FormData(event.currentTarget)
    const file = fields.get('file') as File
    setSending(true)
    setError('')
    try {
      const hash = await crypto.subtle.digest('SHA-256', await file.arrayBuffer())
      const sourceSha256 = Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, '0')).join('')
      const result = await request<Paper>('/api/v1/papers', subject, { method: 'POST', body: JSON.stringify({
        title: fields.get('title'), sourceUrl: fields.get('url'), sourceSha256, points,
      }) })
      navigateTo(paperHref(locale, result.id))
    } catch (err) { setError(copy[(err as Error).message] || copy.unavailable) }
    finally { setSending(false) }
  }
  return <details className="paper-submit"><summary>{copy.submitTitle}</summary>
    <form onSubmit={submit}><fieldset disabled={sending}>
      <label>{copy.title}<input required name="title" maxLength={512} /></label>
      <label>{copy.sourceUrl}<input required name="url" type="url" placeholder="https://" /></label>
      <label>{copy.sourceFile}<input required name="file" type="file" /></label>
      <p>{copy.fileHint}</p>
      {points.map((point, index) => <fieldset key={index} className="paper-point">
        <legend>{copy.point} {index + 1}</legend>
        <label>{copy.locator}<input required value={point.locator} onChange={e => change(index, { locator: e.target.value })} /></label>
        <label>{copy.form}<select value={point.form} onChange={e => change(index, { form: e.target.value as Point['form'] })}>
          {forms.map(form => <option key={form} value={form}>{copy[form]}</option>)}</select></label>
        <label>{copy.quote}<textarea required rows={2} value={point.quote} onChange={e => change(index, { quote: e.target.value })} /></label>
        <label>{copy.statement}<textarea required rows={2} value={point.statement} onChange={e => change(index, { statement: e.target.value })} /></label>
        {points.length > 1 && <button type="button" className="secondary-button" onClick={() => setPoints(points.filter((_, i) => i !== index))}>{copy.remove}</button>}
      </fieldset>)}
      <div className="paper-actions"><button type="button" className="secondary-button" disabled={points.length >= 512} onClick={() => setPoints([...points, freshPoint()])}>{copy.add}</button>
        <button type="submit" className="primary-button">{sending ? copy.sending : copy.submit}</button></div>
      {error && <p role="alert">{error}</p>}
    </fieldset></form>
  </details>
}

function PaperList({ locale, subject, mine, copy }: { locale: Locale; subject: string | null; mine: boolean; copy: Copy }) {
  const [page, setPage] = useState<Page>()
  const [cursor, setCursor] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(true)
  const [retry, setRetry] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    setBusy(true)
    setError('')
    const path = mine ? '/api/v1/account/papers' : '/api/v1/papers'
    request<Page>(path + (cursor ? '?before=' + cursor : ''), mine ? subject : null, { signal: controller.signal })
      .then(data => { if (!controller.signal.aborted) setPage(old => ({ ...data, papers: cursor ? [...(old?.papers ?? []), ...data.papers] : data.papers })) })
      .catch(() => { if (!controller.signal.aborted) setError(copy.unavailable) })
      .finally(() => { if (!controller.signal.aborted) setBusy(false) })
    return () => controller.abort()
  }, [subject, mine, cursor, retry, copy.unavailable])
  return <section><h2>{mine ? copy.mine : copy.backlog}</h2>
    {mine && page && <p>{copy.balance.replace('{credits}', String(page.credits)).replace('{limit}', String(page.pendingLimit))}</p>}
    {page?.papers.length === 0 && <p>{copy.empty}</p>}
    <ul className="paper-list">{page?.papers.map(row => <li key={row.id}><a href={paperHref(locale, row.id)}>{row.title}</a>
      <small>{copy[row.status]} · {row.pointCount} {copy.points}</small></li>)}</ul>
    {busy && <p role="status">{copy.loading}</p>}
    {error ? <p role="alert">{error} <button onClick={() => setRetry(retry + 1)}>{copy.retry}</button></p>
      : page?.nextCursor && <button disabled={busy} className="secondary-button" onClick={() => setCursor(page.nextCursor!)}>{copy.more}</button>}
  </section>
}

function Detail({ locale, subject, id, copy }: { locale: Locale; subject: string | null; id: string; copy: Copy }) {
  const [paper, setPaper] = useState<Paper>()
  const [error, setError] = useState('')
  const [refresh, setRefresh] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    setError('')
    request<Paper>('/api/v1/papers/' + encodeURIComponent(id), subject, { signal: controller.signal })
      .then(result => { if (!controller.signal.aborted) setPaper(result) })
      .catch(err => { if (!controller.signal.aborted) { setPaper(undefined); setError(copy[err.message] || copy.unavailable) } })
    return () => controller.abort()
  }, [id, subject, refresh, copy.unavailable, copy.not_found])
  return <><a className="back-link" href={pageHref(locale, 'papers')}>← {copy.back}</a>
    {error && <p role="alert">{error}</p>}
    {!paper && !error && <p role="status">{copy.loading}</p>}
    {paper && <><h1>{paper.title}</h1><p>{copy[paper.status]} · {paper.pointCount} {copy.points}</p>
      <a href={paper.sourceUrl} target="_blank" rel="noopener noreferrer">{copy.original} ↗</a>
      <p><small>SHA-256 <code>{paper.sourceSha256}</code></small></p>
      <ol className="paper-targets">{paper.points.map((p, i) => <li id={'point-' + (i + 1)} key={p.locator}>
        <h3><a href={'#point-' + (i + 1)}>{p.locator}</a> <small>{copy[p.form]}</small></h3>
        <p>{p.statement}</p><blockquote>{p.quote}</blockquote>
      </li>)}</ol>
      {paper.moderationReason && <p>{paper.moderationReason}</p>}
      {paper.feedback?.map((report, i) => <details key={i}><summary>{copy.feedback} {i + 1}</summary>
        <p>{report.coverage}</p>{report.checks.filter(check => !check.faithful).map(check => <p key={check.locator}><strong>{check.locator}</strong> {check.evidence}</p>)}</details>)}
    </>}
    <button className="secondary-button" onClick={() => setRefresh(refresh + 1)}>{copy.refresh}</button>
  </>
}

export function PapersPage({ locale, subject, id }: { locale: Locale; subject: string | null; id: string | null }) {
  const copy = messages(locale, 'papers')
  return <main className="shell papers-page">{id
    ? <Detail key={id + (subject ?? '')} locale={locale} subject={subject} id={id} copy={copy} />
    : <><h1>{copy.heading}</h1><p>{copy.intro}</p>
      {subject ? <><SubmitInventory subject={subject} locale={locale} copy={copy} />
        <PaperList mine subject={subject} locale={locale} copy={copy} /></>
        : <a href={pageHref(locale, 'account')}>{copy.signIn}</a>}
      <details><summary>{copy.reviewTitle}</summary><p>{copy.reviewHint}</p>
        <a href={pageHref(locale, 'account')}>{copy.reviewAccount}</a></details>
      <PaperList mine={false} subject={null} locale={locale} copy={copy} />
    </>}</main>
}
