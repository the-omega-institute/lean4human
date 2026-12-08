import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { SkillInvocation } from './SkillInvocation'
import { PaperProgress, PaperStatus } from './PaperProgress'
import { paperReviewPrompt, paperSubmitPrompt } from './agentPrompt'
import { formatEventTime, pageHref, type Locale } from './locale'
import { problemHref } from './problems'
import en from './messages/en/papers.json'
import zh from './messages/zh/papers.json'
import { dispositions, ownerActions, paperRequest } from './papers'
import type { DispositionKind, Paper, PaperListPage, PlanResult } from './papers'

type Copy = Record<string, string>
const catalogs: Record<string, Copy> = { en, zh }
const paperHref = (locale: Locale, id: string, mine: boolean) =>
  pageHref(locale, 'papers') + '?id=' + encodeURIComponent(id) + (mine ? '&view=mine' : '')
function errorMessage(copy: Copy, err: unknown) {
  return (err instanceof Error && copy[err.message]) || copy.unavailable
}

function ReportForm({ endpoint, subject, copy, appeal, onSaved }: {
  endpoint: string; subject: string; copy: Copy; appeal?: boolean; onSaved?: () => void
}) {
  const [busy, setBusy] = useState(false)
  const [saved, setSaved] = useState(false)
  const [error, setError] = useState('')
  async function send(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const values = new FormData(event.currentTarget)
    setBusy(true)
    setError('')
    try {
      await paperRequest(endpoint, subject, { method: 'POST', body: JSON.stringify(Object.fromEntries(values)) })
      setSaved(true)
      onSaved?.()
    } catch (err) { setError(errorMessage(copy, err)) }
    finally { setBusy(false) }
  }
  return <details className="paper-submit"><summary>{appeal ? copy.appeal : copy.raiseConcern}</summary>
    {saved ? <p role="status">{copy.reportSent}</p> : <form onSubmit={send}><fieldset disabled={busy}>
      <label>{appeal ? copy.appealReason : copy.concernReason}<textarea name="reason" required /></label>
      {!appeal && <label>{copy.concernEvidence}<textarea name="evidence" required /></label>}
      <button className="secondary-button" type="submit">{copy.send}</button>
      {error && <p role="alert">{error}</p>}
    </fieldset></form>}
  </details>
}

function PaperList({ locale, subject, mine, copy }: { locale: Locale; subject: string | null; mine: boolean; copy: Copy }) {
  const [page, setPage] = useState<PaperListPage>()
  const [cursor, setCursor] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(true)
  const [retry, setRetry] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    setBusy(true)
    setError('')
    const path = mine ? '/api/v1/account/papers' : '/api/v1/papers'
    paperRequest<PaperListPage>(path + (cursor ? '?before=' + encodeURIComponent(cursor) : ''), mine ? subject : null, { signal: controller.signal })
      .then(data => { if (!controller.signal.aborted) setPage(old => ({ ...data, papers: cursor ? [...(old?.papers ?? []), ...data.papers] : data.papers })) })
      .catch(() => { if (!controller.signal.aborted) setError(copy.unavailable) })
      .finally(() => { if (!controller.signal.aborted) setBusy(false) })
    return () => controller.abort()
  }, [subject, mine, cursor, retry, copy.unavailable])
  function reloadFirstPage() { setCursor(''); setRetry(value => value + 1) }
  return <section aria-label={mine ? copy.mine : copy.heading}>
    {mine && page && <p>{copy.balance.replace('{credits}', String(page.credits)).replace('{limit}', String(page.pendingLimit))}</p>}
    {mine && subject && page?.governance && <>
      <p>{copy.creditRules}</p>
      {page.governance.restriction !== 'normal' && <p role="status">{copy[page.governance.restriction]}</p>}
      {page.governance.cases.map(item => <details key={item.id}><summary>{copy.caseTitle} · {copy[item.restriction]}</summary>
        <p>{item.reason}</p><blockquote>{item.evidence}</blockquote>
        <p>{copy['appeal-' + item.appealStatus]}</p>{item.decisionReason && <p>{item.decisionReason}</p>}
        {item.appealStatus === 'available' && <ReportForm endpoint={'/api/v1/account/papers/appeals/' + encodeURIComponent(item.id)}
          subject={subject} copy={copy} appeal onSaved={reloadFirstPage} />}
      </details>)}
    </>}
    {page?.papers.length === 0 && <p>{copy.empty}</p>}
    <ul className="paper-list">{page?.papers.map(row => <li key={row.id}>
      <div><a href={paperHref(locale, row.id, mine)}>{row.title}</a>
        <small>{row.pointCount} {row.pointCount === 1 ? copy.point : copy.points}</small></div>
      <PaperStatus status={row.status} copy={copy} />
    </li>)}</ul>
    {busy && <p role="status">{copy.loading}</p>}
    {error ? <p role="alert">{error} <button onClick={() => setRetry(retry + 1)}>{copy.retry}</button></p>
      : page?.nextCursor && <button disabled={busy} className="secondary-button" onClick={() => setCursor(page.nextCursor!)}>{copy.more}</button>}
  </section>
}

function ResultTarget({ kind, target, locale, points }: {
  kind: DispositionKind; target: string; locale: Locale; points: Paper['points']
}) {
  if (kind === 'local') return <a href={problemHref(locale, target)}>{target}</a>
  if (kind === 'external' && target.startsWith('https://')) return <a href={target} rel="noopener noreferrer" target="_blank">{target}</a>
  const index = kind === 'derived' ? points.findIndex(p => p.locator === target) : -1
  return index >= 0 ? <a href={'#point-' + (index + 1)}>{target}</a> : <span>{target}</span>
}

function Receipt({ copy, result, paper, locale }: { copy: Copy; result: PlanResult; paper: Paper; locale: Locale }) {
  return <p className="paper-receipt"><strong>{copy.result} · {copy['result-' + result.kind]}</strong>{' '}
    {result.draftId && <><span>{copy.draftId} </span><code>{result.draftId}</code>{' '}</>}
    {result.problemId && (result.kind === 'local' || result.publicationStage === 'ready'
      ? <a href={problemHref(locale, result.problemId)}>{result.problemId}</a> : <code>{result.problemId}</code>)}
    {result.publicationStage && <> · {copy['stage-' + result.publicationStage] ?? result.publicationStage}</>}
    {result.target && result.target !== result.problemId && <ResultTarget kind={result.kind} target={result.target} locale={locale} points={paper.points} />}
  </p>
}

function Detail({ locale, subject, id, mine, copy }: { locale: Locale; subject: string | null; id: string; mine: boolean; copy: Copy }) {
  const [paper, setPaper] = useState<Paper>()
  const [error, setError] = useState('')
  const [refresh, setRefresh] = useState(0)
  const [withdrawing, setWithdrawing] = useState(false)
  const endpoint = '/api/v1/papers/' + encodeURIComponent(id)
  useEffect(() => {
    const controller = new AbortController()
    setError('')
    paperRequest<Paper>(endpoint, subject, { signal: controller.signal })
      .then(result => { if (!controller.signal.aborted) setPaper(result) })
      .catch(err => { if (!controller.signal.aborted) { setPaper(undefined); setError(errorMessage(copy, err)) } })
    return () => controller.abort()
  }, [endpoint, subject, refresh, copy])
  async function withdraw() {
    if (!subject) return
    setWithdrawing(true)
    setError('')
    try {
      await paperRequest(endpoint + '/withdraw', subject, { method: 'POST', body: '{}' })
      setRefresh(value => value + 1)
    } catch (err) { setError(errorMessage(copy, err)) }
    finally { setWithdrawing(false) }
  }
  const actions = paper && ownerActions(paper)
  const results = new Map(paper?.planResults?.map(result => [result.locator, result]))
  const blockedIndex = paper?.points.findIndex(point => point.locator === paper.blockedLocator) ?? -1
  return <><a className="back-link" href={pageHref(locale, 'papers') + (mine ? '?view=mine' : '')}>← {mine ? copy.mine : copy.back}</a>
    {error && <p role="alert">{error}</p>}
    {!paper && !error && <p role="status">{copy.loading}</p>}
    {paper && <><h1>{paper.title}</h1>
      <p>{paper.pointCount} {paper.pointCount === 1 ? copy.point : copy.points}</p>
      <PaperProgress status={paper.status} copy={copy}>
        {paper.status === 'verified' && paper.executeAfter && <p>{copy.executeAfter}{' '}
          <time dateTime={paper.executeAfter}>{formatEventTime(locale, paper.executeAfter) ?? paper.executeAfter}</time>
        </p>}
        {paper.status === 'blocked' && <>
          {paper.blockedReason && <p><strong>{copy.blockedReason}</strong> · {copy[paper.blockedReason] ?? paper.blockedReason}</p>}
          {paper.blockedLocator && <p>{copy.affectedItem}{' '}{blockedIndex >= 0
            ? <a href={'#point-' + (blockedIndex + 1)}>{paper.blockedLocator}</a> : paper.blockedLocator}</p>}
          {actions?.revise && <p>{copy.blockedRevision}</p>}
        </>}
        {paper.moderationReason && <p>{paper.moderationReason}</p>}
        {paper.isOwner && paper.supersedes && <p><a href={paperHref(locale, paper.supersedes, mine)}>{copy.previousRound}</a></p>}
        {(results.size > 0 || Boolean(paper.feedback?.length)) && <div className="paper-progress-links">
          {results.size > 0 && <a href="#paper-plan">{copy.itemResults.replace('{count}', String(results.size)).replace('{total}', String(paper.pointCount))}</a>}
          {Boolean(paper.feedback?.length) && <a href="#paper-feedback">{copy.viewFeedback}</a>}
        </div>}
        {actions?.revise && subject && <details className="paper-revise">
          <summary>{copy.revise}</summary>
          <SkillInvocation locale={locale} label={copy.revise} prompt={paperSubmitPrompt(locale, paper.id)} />
        </details>}
        <div className="paper-progress-actions">
          <button className="secondary-button" onClick={() => setRefresh(value => value + 1)}>{copy.refresh}</button>
          {actions?.withdraw && subject && <button className="secondary-button" disabled={withdrawing} onClick={withdraw}>{copy.withdraw}</button>}
        </div>
      </PaperProgress>
      {paper.paperIdentity && <p>{copy.identity} <a href={paper.paperIdentity} target="_blank" rel="noopener noreferrer">{paper.paperIdentity}</a></p>}
      <a href={paper.sourceUrl} target="_blank" rel="noopener noreferrer">{copy.original} ↗</a>
      <p><small>{copy.originalDigest} <code>{paper.sourceSha256}</code></small></p>
      <h2 id="paper-plan" tabIndex={-1}>{copy.dispositionPlan}</h2>
      <ul className="paper-plan-counts">{dispositions.map(kind => {
        const count = paper.points.filter(point => point.disposition?.kind === kind).length
        return count ? <li key={kind}>{copy['kind-' + kind]} · {count}</li> : null
      })}</ul>
      <ol className="paper-targets">{paper.points.map((point, index) => {
        const d = point.disposition
        const result = results.get(point.locator)
        return <li id={'point-' + (index + 1)} key={point.locator}>
          <h3><a href={'#point-' + (index + 1)}>{point.locator}</a> <small>{copy[point.form]}</small></h3>
          <p>{point.statement}</p><blockquote>{point.quote}</blockquote>
          {d && <><h4>{copy.proposed} · {copy['kind-' + d.kind]}</h4>
            {d.target && <ResultTarget kind={d.kind} target={d.target} locale={locale} points={paper.points} />}
            {d.kind === 'create' && d.publication && <details><summary>{copy.targetReview}</summary>
              {point.reviewMaterial && <>
                <details><summary>{copy.manuscript}</summary><code>{point.reviewMaterial.sourceDigest}</code><pre>{point.reviewMaterial.manuscript}</pre></details>
                <details><summary>{copy.leanFile}</summary><code>{point.reviewMaterial.targetDigest}</code><pre>{point.reviewMaterial.lean}</pre></details>
              </>}
              <details><summary>{copy.publicationJson}</summary><pre>{JSON.stringify(d.publication, null, 2)}</pre></details>
              {d.proposal && <details><summary>{copy.proposalJson}</summary><pre>{JSON.stringify(d.proposal, null, 2)}</pre></details>}
            </details>}
            <p>{d.reason}</p><details><summary>{copy.searchEvidence}</summary><p>{d.searchEvidence}</p></details></>}
          {result && <Receipt result={result} paper={paper} copy={copy} locale={locale} />}
        </li>
      })}</ol>
      {paper.feedback?.map((report, i) => <details key={i} id={i === 0 ? 'paper-feedback' : undefined}><summary>{copy.feedback} {i + 1}</summary>
        <p>{report.coverage}</p>{report.checks.map(check => <div key={check.locator}>
          <p><strong>{check.locator}</strong> · {check.evidence}</p>
          {check.disposition && <><p>{copy['kind-' + check.disposition.kind]} · {check.disposition.reason}</p>
            {check.disposition.target && <ResultTarget kind={check.disposition.kind} target={check.disposition.target} locale={locale} points={paper.points} />}
            <p>{check.disposition.searchEvidence}</p></>}
        </div>)}</details>)}
      {subject && paper.canReportConcern && <ReportForm endpoint={endpoint + '/concerns'} subject={subject} copy={copy} />}
    </>}
    {!paper && error && <button className="secondary-button" onClick={() => setRefresh(value => value + 1)}>{copy.retry}</button>}
  </>
}

export default function PapersPage({ locale, subject, query }: { locale: Locale; subject: string | null; query: URLSearchParams }) {
  const copy = catalogs[locale] ?? en
  const id = query.get('id')
  const mine = Boolean(subject && query.get('view') === 'mine')
  const href = pageHref(locale, 'papers')
  if (id) return <main className="shell papers-page"><Detail key={id} locale={locale} subject={subject} id={id} mine={mine} copy={copy} /></main>
  return <main className="shell papers-page">
    {mine ? <>
      <a className="back-link" href={href}>← {copy.heading}</a>
      <h1>{copy.mine}</h1>
    </> : <>
      <header className="paper-catalog-heading"><h1>{copy.heading}</h1>
        {subject && <a href={href + '?view=mine'}>{copy.mine}</a>}
      </header>
      <div className="paper-catalog-actions">
        <section className="paper-skill-panel" id="paper-submit" aria-labelledby="paper-submit-title">
          <h2 id="paper-submit-title">{copy.submitPrompt}</h2>
          <p>{copy.submitHint}</p>
          <SkillInvocation locale={locale} label={copy.submitPrompt} prompt={paperSubmitPrompt(locale)} />
        </section>
        <section className="paper-skill-panel" id="paper-review" aria-labelledby="paper-review-title">
          <h2 id="paper-review-title">{copy.reviewPrompt}</h2>
          <p>{copy.reviewHint}</p>
          <SkillInvocation locale={locale} label={copy.reviewPrompt} prompt={paperReviewPrompt(locale)} />
        </section>
      </div>
    </>}
    <PaperList key={mine ? 'mine' : 'public'} mine={mine} subject={mine ? subject : null} locale={locale} copy={copy} />
  </main>
}
