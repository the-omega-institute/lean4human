import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { formatEventTime, navigateTo, pageHref, type Locale } from './locale'
import { problemHref } from './problems'
import en from './messages/en/papers.json'
import zh from './messages/zh/papers.json'
import { dispositions, editPoint, inventoryPayload, needsTarget, ownerActions, paperRequest, reviewTemplates, sourceForms } from './papers'
import type { DispositionKind, EditablePoint, Paper, PaperListPage, PlanResult } from './papers'
import './papers.css'

type Copy = Record<string, string>
const catalogs: Record<string, Copy> = { en, zh }
const paperHref = (locale: Locale, id: string) => pageHref(locale, 'papers') + '?id=' + encodeURIComponent(id)
function errorMessage(copy: Copy, err: unknown) {
  return (err instanceof Error && copy[err.message]) || copy.unavailable
}

function SubmitInventory({ locale, copy, subject, prior }: { locale: Locale; copy: Copy; subject: string; prior?: Paper }) {
  const [points, setPoints] = useState<EditablePoint[]>(() => prior?.points.map(editPoint) ?? [editPoint()])
  const [sending, setSending] = useState(false)
  const [error, setError] = useState('')
  function change(index: number, patch: Partial<EditablePoint>) {
    setPoints(rows => rows.map((row, i) => i === index ? { ...row, ...patch } : row))
  }
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const fields = new FormData(event.currentTarget)
    setSending(true)
    setError('')
    try {
      const payload = await inventoryPayload(fields, points, prior)
      const result = await paperRequest<Paper>('/api/v1/papers', subject, { method: 'POST', body: JSON.stringify(payload) })
      navigateTo(paperHref(locale, result.id))
    } catch (err) { setError(errorMessage(copy, err)) }
    finally { setSending(false) }
  }
  return <details className="paper-submit"><summary>{prior ? copy.revise : copy.submitTitle}</summary>
    <form onSubmit={submit}><fieldset disabled={sending}>
      <label>{copy.title}<input required name="title" defaultValue={prior?.title} maxLength={512} /></label>
      <label>{copy.identity}<input required name="paperIdentity" type="url" pattern="https://.+" defaultValue={prior?.paperIdentity} readOnly={Boolean(prior?.paperIdentity)} placeholder="https://doi.org/…" /></label>
      <label>{copy.sourceUrl}<input required name="url" type="url" pattern="https://.+" defaultValue={prior?.sourceUrl} placeholder="https://" /></label>
      {prior ? <p><small>{copy.frozenFile} <code>{prior.sourceSha256}</code></small></p> : <>
        <label>{copy.sourceFile}<input required name="file" type="file" /></label>
        <p>{copy.fileHint}</p>
      </>}
      {points.map((point, index) => {
        const d = point.disposition
        return <fieldset key={index} className="paper-point">
          <legend>{copy.point} {index + 1}</legend>
          <label>{copy.locator}<input required value={point.locator} onChange={e => change(index, { locator: e.target.value })} /></label>
          <label>{copy.form}<select value={point.form} onChange={e => change(index, { form: e.target.value as EditablePoint['form'] })}>
            {sourceForms.map(form => <option key={form} value={form}>{copy[form]}</option>)}</select></label>
          <label>{copy.quote}<textarea required rows={2} value={point.quote} onChange={e => change(index, { quote: e.target.value })} /></label>
          <label>{copy.statement}<textarea required rows={2} value={point.statement} onChange={e => change(index, { statement: e.target.value })} /></label>
          <label>{copy.proposed}<select required value={d.kind}
            onChange={e => change(index, { disposition: { ...d, kind: e.target.value as DispositionKind, target: '' } })}>
            <option value="">{copy.chooseDisposition}</option>
            {dispositions.map(kind => <option key={kind} value={kind}>{copy['kind-' + kind]}</option>)}
          </select></label>
          {needsTarget(d.kind) && <label>{copy['target-' + d.kind]}<input required
            type={d.kind === 'external' ? 'url' : 'text'} pattern={d.kind === 'external' ? 'https://.+' : undefined}
            value={d.target ?? ''} onChange={e => change(index, { disposition: { ...d, target: e.target.value } })} /></label>}
          {d.kind === 'create' && <>
            <p>{copy.createReviewHint} <a href="/api/openapi.json" target="_blank" rel="noreferrer">{copy.apiReference} ↗</a></p>
            {(!d.publicationText || !d.proposalText) && <button className="secondary-button" type="button" onClick={event => {
              const fields = new FormData(event.currentTarget.form!)
              const template = reviewTemplates(point, String(fields.get('url') ?? ''), String(fields.get('title') ?? ''))
              change(index, { disposition: { ...d, publicationText: d.publicationText || template.publicationText, proposalText: d.proposalText || template.proposalText } })
            }}>{copy.fillTemplate}</button>}
            <label>{copy.publicationJson}<textarea required rows={6} spellCheck={false} className="paper-json"
              value={d.publicationText ?? ''} onChange={e => change(index, { disposition: { ...d, publicationText: e.target.value } })} /></label>
            <label>{copy.proposalJson}<textarea required rows={6} spellCheck={false} className="paper-json"
              value={d.proposalText ?? ''} onChange={e => change(index, { disposition: { ...d, proposalText: e.target.value } })} /></label>
          </>}
          <label>{copy['reason-' + d.kind] ?? copy.reason}<textarea required rows={2} value={d.reason}
            onChange={e => change(index, { disposition: { ...d, reason: e.target.value } })} /></label>
          <label>{copy.searchEvidence}<textarea required rows={2} value={d.searchEvidence}
            onChange={e => change(index, { disposition: { ...d, searchEvidence: e.target.value } })} /></label>
          {points.length > 1 && <button type="button" className="secondary-button" onClick={() => setPoints(points.filter((_, i) => i !== index))}>{copy.remove}</button>}
        </fieldset>
      })}
      <div className="paper-actions"><button type="button" className="secondary-button" disabled={points.length >= 512} onClick={() => setPoints([...points, editPoint()])}>{copy.add}</button>
        <button type="submit" className="primary-button">{sending ? copy.sending : copy.submit}</button></div>
      {error && <p role="alert">{error}</p>}
    </fieldset></form>
  </details>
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
  return <section><h2>{mine ? copy.mine : copy.backlog}</h2>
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
    <ul className="paper-list">{page?.papers.map(row => <li key={row.id}><a href={paperHref(locale, row.id)}>{row.title}</a>
      <small>{copy[row.status]} · {row.pointCount} {copy.points}</small></li>)}</ul>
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

function Detail({ locale, subject, id, copy }: { locale: Locale; subject: string | null; id: string; copy: Copy }) {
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
  return <><a className="back-link" href={pageHref(locale, 'papers')}>← {copy.back}</a>
    {error && <p role="alert">{error}</p>}
    {!paper && !error && <p role="status">{copy.loading}</p>}
    {paper && <><h1>{paper.title}</h1><p>{copy[paper.status]} · {paper.pointCount} {copy.points}</p>
      {paper.paperIdentity && <p>{copy.identity} <a href={paper.paperIdentity} target="_blank" rel="noopener noreferrer">{paper.paperIdentity}</a></p>}
      <a href={paper.sourceUrl} target="_blank" rel="noopener noreferrer">{copy.original} ↗</a>
      <p><small>{copy.originalDigest} <code>{paper.sourceSha256}</code></small></p>
      {paper.executeAfter && paper.status === 'verified' && <p>{copy.executeAfter} {formatEventTime(locale, paper.executeAfter) ?? paper.executeAfter}</p>}
      {paper.blockedReason && <p role="status">{copy.blockedReason} · {copy[paper.blockedReason] ?? paper.blockedReason} {paper.blockedLocator}</p>}
      {paper.status === 'blocked' && actions?.revise && <p>{copy.blockedRevision}</p>}
      <h2>{copy.dispositionPlan}</h2>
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
      {paper.moderationReason && <p>{paper.moderationReason}</p>}
      {paper.feedback?.map((report, i) => <details key={i}><summary>{copy.feedback} {i + 1}</summary>
        <p>{report.coverage}</p>{report.checks.map(check => <div key={check.locator}>
          <p><strong>{check.locator}</strong> · {check.evidence}</p>
          {check.disposition && <><p>{copy['kind-' + check.disposition.kind]} · {check.disposition.reason}</p>
            {check.disposition.target && <ResultTarget kind={check.disposition.kind} target={check.disposition.target} locale={locale} points={paper.points} />}
            <p>{check.disposition.searchEvidence}</p></>}
        </div>)}</details>)}
      {actions?.revise && subject && <SubmitInventory prior={paper} subject={subject} locale={locale} copy={copy} />}
      {actions?.withdraw && subject && <button className="secondary-button" disabled={withdrawing} onClick={withdraw}>{copy.withdraw}</button>}
      {subject && <ReportForm endpoint={endpoint + '/concerns'} subject={subject} copy={copy} />}
    </>}
    <button className="secondary-button" onClick={() => setRefresh(refresh + 1)}>{copy.refresh}</button>
  </>
}

export default function PapersPage({ locale, subject, id }: { locale: Locale; subject: string | null; id: string | null }) {
  const copy = catalogs[locale] ?? en
  return <main className="shell papers-page">{id
    ? <Detail key={id} locale={locale} subject={subject} id={id} copy={copy} />
    : <><h1>{copy.heading}</h1><p>{copy.intro}</p>
      {subject ? <><SubmitInventory subject={subject} locale={locale} copy={copy} />
        <PaperList mine subject={subject} locale={locale} copy={copy} /></>
        : <a href={pageHref(locale, 'account')}>{copy.signIn}</a>}
      <details><summary>{copy.reviewTitle}</summary><p>{copy.reviewHint}</p>
        <a href={pageHref(locale, 'account')}>{copy.reviewAccount}</a></details>
      <PaperList mine={false} subject={null} locale={locale} copy={copy} />
    </>}</main>
}
