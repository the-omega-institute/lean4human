import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { usePaperRefresh } from './usePaperRefresh'
import { progressChanged, submissionGroup, submissionWait } from './papers'
import { paperReturnHref } from './paperRoutes'
import type { FormEvent } from 'react'
import { SkillInvocation } from './SkillInvocation'
import { ResearchAgreement } from './ResearchConsent'
import { Activity, ArrowDown, ArrowUpRight, BookOpenText, FilePenLine, Library, ListChecks, NotebookPen, UserRound } from 'lucide-react'
import type { BrowserAccount } from './useBrowserAccount'
import { PaperAssignments } from './PaperAssignments'
import { CurrentRevision, RoundCatalog, RoundRows, TreeReader, WorkCatalog, WorkDetail } from './PaperDirectory'
import { PaperProgress, PaperStatus } from './PaperProgress'
import { ConsensusTally, FindingResults, PaperHistory, PublicAlias } from './PaperHistory'
import { ccBy, LicenseNotice, PaperInventory, PaperSubmission, ResultTarget, RoundProblems } from './PaperInventory'
import { paperCommentPrompt, paperReviewPrompt, paperSubmitPrompt } from './agentPrompt'
import { formatEventTime, pageHref, type Locale } from './locale'
import en from './messages/en/papers.json'
import zh from './messages/zh/papers.json'
import { commentList, ownerActions, paperComment, paperDetail, paperRequest, personalPaperList, versionList } from './papers'
import type { Paper, PaperComment, PaperListPage, PaperVersion } from './papers'
import { publicRevision, unresolvedPoints } from './papers'
import { contributionTermsHref, paperHref, type PaperRoute } from './paperRoutes'
import { ShareHonorBar } from './ShareHonorBar'
import { buildPaperWorkTrophySubject } from './trophyCard'
import { WorkKnowledgeGraph } from './WorkKnowledgeGraph'
import { countGraphItems, itemsFromPaper } from './workKnowledgeGraphModel'

type Copy = typeof en & Record<string, string>
const catalogs: Record<string, Copy> = { en, zh }
const PaperEditor = lazy(() => import('./PaperEditor'))
const PaperNominations = lazy(() => import('./PaperNominations.tsx'))

function errorMessage(copy: Copy, err: unknown) {
  return err instanceof Error && Object.hasOwn(copy, err.message) ? copy[err.message] : copy.unavailable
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
    {saved ? <p role="status">{appeal ? copy.appealSent : copy.concernSent}</p> : <form onSubmit={send}><fieldset disabled={busy}>
      <label>{appeal ? copy.appealReason : copy.concernReason}<textarea name="reason" required /></label>
      {!appeal && <label>{copy.concernEvidence}<textarea name="evidence" required /></label>}
      <button className="secondary-button" type="submit">{copy.send}</button>
      {error && <p role="alert">{error}</p>}
    </fieldset></form>}
  </details>
}

export function SubmissionBalance({ page, locale }: { page: PaperListPage; locale: Locale }) {
  const copy: Copy = catalogs[locale] ?? en
  const { credits, pendingSlots, pendingLimit, creditBreakdown, submissionQuota } = page
  const available = Math.max(0, pendingLimit - pendingSlots.length)
  return <section className="paper-submissions submission-balance" aria-labelledby="submission-balance">
    <h2 id="submission-balance" tabIndex={-1}>{copy.balance.replace('{available}', String(available))
      .replace('{used}', String(pendingSlots.length)).replace('{limit}', String(pendingLimit))}</h2>
    {page.governance.restriction !== 'normal' && <p role="status">{copy[page.governance.restriction]}</p>}
    {pendingSlots.length > pendingLimit ? <p role="status">{copy.slotsOverLimit}</p>
      : pendingLimit > 0 && available === 0 && <p role="status">{copy.slotsFull}</p>}
    <p>{copy.slotRules.replace('{base}', String(submissionQuota.base))
      .replace('{creditsPerSlot}', String(submissionQuota.creditsPerSlot)).replace('{cap}', String(submissionQuota.cap))}</p>
    {pendingSlots.length > 0 && <ul className="paper-list">{pendingSlots.map(slot => <li key={slot.id}>
      <a className="paper-record" href={paperHref(locale, { mine: true, id: slot.id })}>
        <BookOpenText className="paper-record-icon" aria-hidden="true" size={20} />
        <span className="paper-record-text">
          <span className="paper-record-title">{slot.title}</span>
          <span className="paper-record-meta"><span>{copy[submissionWait(slot)]}</span>
            <span>{copy.slotVotes.replace('{votes}', String(slot.approvals)).replace('{required}', String(slot.approvalThreshold))}</span>
          </span>
        </span>
        <ArrowUpRight size={18} aria-hidden="true" />
      </a>
    </li>)}</ul>}
    <h2>{copy.balanceCredits.replace('{credits}', String(credits))}</h2>
    <p>{copy.creditBreakdown.replace('{earned}', String(creditBreakdown.earned))
      .replace('{missed}', String(creditBreakdown.missed)).replace('{orcid}', String(creditBreakdown.orcid))}</p>
    <p>{copy.creditRules} <a href={pageHref(locale, 'account/agent-activity')}>{copy.creditReceipts}</a></p>
  </section>
}

export function PaperCases({ locale, subject, cases, onSaved }: {
  locale: Locale; subject: string; cases: PaperListPage['governance']['cases']; onSaved: () => void
}) {
  const copy: Copy = catalogs[locale] ?? en
  return <section className="paper-submissions paper-cases" aria-labelledby="paper-cases">
    <h2 id="paper-cases" tabIndex={-1}>{copy.casesHeading}</h2>
    {!cases.length && <p>{copy.noCases}</p>}
    {cases.map(item => <details key={item.id}>
      <summary>{copy.caseTitle} · {copy[item.restriction]} · {copy['appeal-' + item.appealStatus] ?? copy.unknown}</summary>
      <p>{copy.caseRound} <code>{item.paperId}</code></p>
      <p>{item.reason}</p><blockquote>{item.evidence}</blockquote>
      {item.decisionReason && <p>{item.decisionReason}</p>}
      {item.appealStatus === 'available' && <ReportForm endpoint={'/api/v1/account/papers/appeals/' + encodeURIComponent(item.id)}
        subject={subject} copy={copy} appeal onSaved={onSaved} />}
    </details>)}
  </section>
}

function PersonalList({ locale, subject, copy, hash, checking, onAccessChange }: {
  locale: Locale; subject: string; copy: Copy; hash: string; checking: boolean; onAccessChange: () => void
}) {
  const [page, setPage] = useState<PaperListPage>()
  const [cursor, setCursor] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(true)
  const [retry, setRetry] = useState(0)
  // A bookmark can arrive before the session or the first page. Paging, refreshing
  // or rechecking the same account must not pull focus away from the reader.
  const focused = useRef('')
  const target = hash === '#assignment-heading' ? 'assignment-heading'
    : hash === '#submission-balance' || hash === '#paper-cases'
      ? page ? hash.slice(1) : error ? 'personal-papers-error' : '' : ''
  useLayoutEffect(() => {
    if (!target) { focused.current = ''; return }
    if (checking || focused.current === target) return
    const heading = document.getElementById(target)
    if (!heading) return
    focused.current = target
    if (document.activeElement?.matches('main :is(input, textarea, select, summary, button, a)')) return
    heading.focus({ preventScroll: true })
    heading.scrollIntoView({ block: 'start' })
  }, [checking, target])
  useEffect(() => {
    const controller = new AbortController()
    setBusy(true)
    setError('')
    const path = '/api/v1/account/papers'
    paperRequest(path + (cursor ? '?before=' + encodeURIComponent(cursor) : ''), subject, { signal: controller.signal })
      .then(data => personalPaperList.parse(data))
      .then(data => { if (!controller.signal.aborted) setPage(old => ({ ...data, papers: cursor ? [...(old?.papers ?? []), ...data.papers] : data.papers })) })
      .catch(() => { if (!controller.signal.aborted) setError(copy.unavailable) })
      .finally(() => { if (!controller.signal.aborted) setBusy(false) })
    return () => controller.abort()
  }, [subject, cursor, retry, copy.unavailable])
  function reloadFirstPage() { setCursor(''); setRetry(value => value + 1) }
  return <section aria-label={copy.mine}>
    <PaperAssignments subject={subject} locale={locale} copy={copy} onAccessChange={onAccessChange} />
    {page && <>
      <SubmissionBalance page={page} locale={locale} />
      <PaperCases locale={locale} subject={subject} cases={page.governance.cases} onSaved={reloadFirstPage} />
    </>}
    {page?.papers.length === 0 && page.pendingSlots.length === 0 && <p>{copy.empty}</p>}
    {page && (['authorAction', 'awaiting', 'pastRounds'] as const).map(group => {
      const rows = page.papers.filter(row => submissionGroup(row.status) === group)
      return rows.length > 0 && <section className="paper-submissions" key={group}>
        <h2>{copy[group]}{!page.nextCursor && <small> · {rows.length}</small>}</h2>
        {group === 'authorAction' && <p>{copy.authorActionHelp}</p>}
        <RoundRows rounds={rows} locale={locale} copy={copy} mine />
      </section>
    })}
    {busy && <p role="status">{copy.loading}</p>}
    {error ? <p id="personal-papers-error" tabIndex={-1} role="alert">{error} <button className="secondary-button" onClick={() => setRetry(retry + 1)}>{copy.retry}</button></p>
      : page?.nextCursor && <button disabled={busy} className="secondary-button" onClick={() => setCursor(page.nextCursor!)}>{copy.more}</button>}
  </section>
}

// How the catalog records reuse and who is named where: charters and correctors
// under a hashed pseudonym, reviewers not at all. Placed after the list, so the
// papers stay first on every screen width.
function PaperRules({ locale, copy }: { locale: Locale; copy: Copy }) {
  const rules = [
    { title: copy.rulesReuse, text: copy.rulesReuseText },
    { title: copy.rulesAlias, text: copy.rulesAliasText },
    { title: copy.rulesPrivate, text: copy.rulesPrivateText },
  ]
  return <aside className="paper-rules" id="paper-rules" aria-labelledby="paper-rules-title">
    <h2 id="paper-rules-title">{copy.rulesTitle}</h2>
    <dl>{rules.map(rule => <div key={rule.title}><dt>{rule.title}</dt><dd>{rule.text}</dd></div>)}</dl>
    <p className="paper-rules-links">
      <a href={pageHref(locale, 'story')}>{copy.rulesStory}</a>
      <a href={pageHref(locale, 'leaderboard')}>{copy.rulesLeaderboard}</a>
    </p>
  </aside>
}

function PublicRoundRecords({ kind, paper, copy, locale, commentId, onLatest }: {
  onLatest?: (version: PaperVersion | null | undefined) => void
  kind: 'comments' | 'versions'; paper: Paper; copy: Copy; locale: Locale; commentId?: string | null
}) {
  const [comments, setComments] = useState<PaperComment[]>([])
  const [versions, setVersions] = useState<PaperVersion[]>([])
  const [next, setNext] = useState<string | null>(null)
  const [cursor, setCursor] = useState('')
  const [retry, setRetry] = useState(0)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState(false)
  useEffect(() => {
    const controller = new AbortController()
    setLoading(true)
    setError(false)
    if (!cursor) onLatest?.(undefined)
    const path = '/api/v1/papers/' + encodeURIComponent(paper.id) + '/' + kind
      + (commentId ? '/' + encodeURIComponent(commentId) : '')
      + (cursor ? '?before=' + encodeURIComponent(cursor) : '')
    paperRequest(path, null, { signal: controller.signal }).then(data => {
      if (controller.signal.aborted) return
      if (kind === 'comments') {
        const page = commentId ? { comments: [paperComment.parse(data)], nextCursor: null } : commentList.parse(data)
        if (commentId && page.comments[0].id !== commentId) throw new Error('unavailable')
        const rows = page.comments
        setNext(page.nextCursor)
        setComments(previous => cursor ? [...previous, ...rows] : rows)
      } else {
        const page = versionList.parse(data)
        const rows = page.papers
        if (!cursor) onLatest?.(rows[0] ?? null)
        setNext(page.nextCursor)
        setVersions(previous => cursor ? [...previous, ...rows] : rows)
      }
    }).catch(() => {
      if (controller.signal.aborted) return
      if (!cursor) onLatest?.(null)
      setError(true)
    })
      .finally(() => { if (!controller.signal.aborted) setLoading(false) })
    return () => controller.abort()
  }, [paper.id, cursor, kind, retry, commentId, onLatest])
  useEffect(() => {
    if (commentId && (!location.hash || location.hash === '#paper-comments') && comments.some(row => row.id === commentId)) document.getElementById('comment-' + commentId)?.scrollIntoView()
  }, [comments, commentId])
  return <section className="paper-records" id={'paper-' + kind}>
    {kind === 'comments' ? <h3>{copy.commentAuthors}</h3> : <h2>{copy.versions}</h2>}
    {kind === 'comments' && <>
      <ul>{comments.map(comment => {
        const index = paper.points.findIndex(point => point.locator === comment.locator)
        return <li key={comment.id} id={'comment-' + comment.id}>
          <div className="paper-correction-byline"><PublicAlias id={comment.contributor} copy={copy} />
            <a href={paperHref(locale, { id: paper.id, commentId: comment.id }) + '#paper-comments'}><time dateTime={comment.createdAt}>{formatEventTime(locale, comment.createdAt) ?? comment.createdAt}</time></a>
          </div>
          <LicenseNotice value={comment.contentLicense} copy={copy} locale={locale} />
          {comment.message.length > 200
            ? <details className="paper-correction-text" open={commentId === comment.id || undefined}>
                <summary>{copy.readCorrection}</summary><p>{comment.message}</p>
              </details>
            : comment.message ? <p>{comment.message}</p> : <a href={paperHref(locale, { id: paper.id, commentId: comment.id }) + '#paper-comments'}>{copy.readCorrection}</a>}
          {comment.locator && (index >= 0 ? <a href={'#point-' + (index + 1)}>{paper.points[index].locatorLabel ?? comment.locator}</a> : <span>{comment.locatorLabel ?? comment.locator}</span>)}{' '}
        </li>
      })}</ul>
      {commentId && <a href={paperHref(locale, { id: paper.id }) + '#paper-comments'}>{copy.allComments}</a>}
      {!comments.length && !loading && !error && <p>{copy.noComments}</p>}
      <details><summary>{copy.commentPrompt}</summary>
        <PaperSubmission locale={locale} copy={copy} label={copy.commentPrompt} prompt={paperCommentPrompt(locale, paper.id)} />
      </details>
    </>}
    {kind === 'versions' && <ul>{versions.map(version => <li key={version.id}>
      <a href={paperHref(locale, { id: version.id })} aria-current={version.id === paper.id ? 'page' : undefined}>{version.title} · <code>{version.id}</code></a>{' '}
      <PaperStatus status={version.status} copy={copy} />
      <div className="paper-correction-byline">
        {version.submittedAt && <small>{copy.submittedOn}{' '}<time dateTime={version.submittedAt}>{formatEventTime(locale, version.submittedAt) ?? version.submittedAt}</time></small>}
        {version.contributor && <><small>{copy.roundSubmitter}</small><PublicAlias id={version.contributor} copy={copy} /></>}
      </div>
      {version.supersedes && <a href={paperHref(locale, { id: version.supersedes })}>{copy.previousRound}</a>}
    </li>)}</ul>}
    {error && <><p role="alert">{copy.unavailable}</p><button type="button" onClick={() => setRetry(value => value + 1)}>{copy.retry}</button></>}
    {loading && <p role="status">{copy.loading}</p>}
    {next && !loading && !error && <button type="button" onClick={() => setCursor(next)}>{copy.moreRecords}</button>}
  </section>
}

// Rounds past review whose public receipts may be shared as a cartography card.
const shareStatuses = new Set(['verified', 'materializing', 'completed'])

// The round's executed receipts as a knowledge graph, and on the public view of a
// reviewed round the share bar for its cartography card.
function RoundGraph({ paper, locale, copy, mine }: { paper: Paper; locale: Locale; copy: Copy; mine: boolean }) {
  const items = itemsFromPaper(paper.points, paper.planResults)
  if (!items.length) return null
  const share = !mine && (!paper.treeScope || paper.treeScope.public === true) && shareStatuses.has(paper.status) ? buildPaperWorkTrophySubject({
    locale, workId: paper.id, title: paper.title, identityConfirmed: Boolean(paper.paperIdentity),
    sourceUrl: paper.paperIdentity ?? paper.sourceUrl ?? null, edgeCounts: paper.edgeCounts ?? countGraphItems(items),
    contributor: paper.contributor, addressedCommentCount: paper.addressedComments?.length,
    canonicalPath: paperHref(locale, { id: paper.id }), publicWork: true, includesPrivateReview: false,
  }) : null
  return <>
    <WorkKnowledgeGraph items={items} title={paper.title} locale={locale} copy={copy} sourceNote={copy.graphFromRound} />
    {share && <ShareHonorBar variant="featured" subject={share} />}
  </>
}

function Detail({ locale, subject, id, route, copy, hash }: {
  locale: Locale; subject: string | null; id: string; route: PaperRoute; copy: Copy; hash: string
}) {
  const mine = Boolean(subject && route.mine)
  const { commentId } = route
  const [paper, setPaper] = useState<Paper>()
  const [latest, setLatest] = useState<PaperVersion | null>()
  const [error, setError] = useState('')
  const [withdrawing, setWithdrawing] = useState(false)
  const [observed, setObserved] = useState('')
  const [refresh, setRefresh] = useState(0)
  const current = useRef<Paper | undefined>(undefined)
  const endpoint = '/api/v1/papers/' + encodeURIComponent(id)
  const read = useCallback(async (signal: AbortSignal) => {
    try {
      const previous = current.current
      const changed = !previous || progressChanged(previous,
        await paperRequest(endpoint + '?progress=true', subject, { signal }))
      if (signal.aborted) return
      if (changed) {
        const result = paperDetail.parse(await paperRequest(endpoint, subject, { signal }))
        if (signal.aborted) return
        current.current = result
        setPaper(result)
      }
      setError('')
      setObserved(new Date().toISOString())
    } catch (err) {
      if (signal.aborted) return
      const status = err && typeof err === 'object' && 'status' in err ? Number(err.status) : 0
      if (status >= 400 && status < 500) {
        current.current = undefined
        setPaper(undefined)
      }
      setError(errorMessage(copy, err))
      throw err
    }
  }, [endpoint, subject, copy])
  const retry = usePaperRefresh(read)
  function reload() {
    current.current = undefined
    setRefresh(value => value + 1)
    retry()
  }
  const ready = Boolean(paper)
  useLayoutEffect(() => {
    if (ready && hash && !hash.startsWith('#point-') && hash !== '#paper-plan') {
      document.getElementById(hash.slice(1))?.scrollIntoView({ block: 'start' })
    }
  }, [ready, hash])
  async function withdraw() {
    if (!subject) return
    setWithdrawing(true)
    setError('')
    try {
      await paperRequest(endpoint + '/withdraw', subject, { method: 'POST', body: '{}' })
      reload()
    } catch (err) { setError(errorMessage(copy, err)) }
    finally { setWithdrawing(false) }
  }
  const actions = paper && ownerActions(paper)
  const revision = paper && publicRevision(paper, latest)
  const unresolved = paper?.status === 'changes-requested' ? unresolvedPoints(paper.points) : []
  const results = new Map(paper?.planResults?.map(result => [result.locator, result]))
  const blockedIndex = paper?.points.findIndex(point => point.locator === paper.blockedLocator) ?? -1
  return <><a className="back-link" href={paperReturnHref(locale, route)}>← {mine ? copy.mine : route.from?.view === 'rounds' ? copy.roundsTab : copy.back}</a>
    {error && <p role="alert">{error}</p>}
    {!paper && !error && <p role="status">{copy.loading}</p>}
    {paper && <><header className="paper-reading-heading">
      <h1>{paper.title}</h1>
      <nav className="paper-reading-links" aria-label={copy.paperNavigation}>
        <a href="#paper-plan"><BookOpenText size={17} aria-hidden="true" />
          {copy.readInventory.replace('{count}', String(paper.pointCount))}<ArrowDown size={14} aria-hidden="true" />
        </a>
        <a href="#paper-timeline">{copy.timeline}</a>
        <a href="#paper-participants">{copy.participants}</a>
        {paper.canComment && <><a href="#paper-comments">{copy.comments}</a><a href="#paper-versions">{copy.versions}</a></>}
        {subject && paper.canReportConcern && <a href="#paper-concern">{copy.raiseConcern}</a>}
        {subject && <a href={paperHref(locale, { mine: true })}>{copy.mine}</a>}
        {paper.sourceUrl && <a href={paper.sourceUrl} target="_blank" rel="noopener noreferrer">{copy.original}<ArrowUpRight size={15} aria-hidden="true" /></a>}
      </nav>
      <LicenseNotice value={paper.contentLicense} copy={copy} locale={locale} />
      <details className="paper-source"><summary>{copy.sourceRecord}</summary>
        <dl>{paper.paperIdentity && <><dt>{copy.identity}</dt><dd><a href={paper.paperIdentity} target="_blank" rel="noopener noreferrer">{paper.paperIdentity}</a></dd></>}
          <dt>{copy.reviewRevision}</dt><dd><a href={paperHref(locale, { id: paper.id, mine })}><code>{paper.id}</code></a></dd>
          <dt>{copy.originalDigest}</dt><dd><code>{paper.sourceSha256}</code></dd>
        </dl>
      </details>
    </header>
      <PaperProgress status={paper.status} copy={copy} tally={<ConsensusTally paper={paper} copy={copy} />}>
        {paper.status === 'blocked' && <>
          {paper.blockedReason && <p><strong>{copy.blockedReason}</strong> · {copy[paper.blockedReason] ?? paper.blockedReason}</p>}
          {paper.blockedLocator && <p>{copy.affectedItem}{' '}{blockedIndex >= 0
            ? <a href={'#point-' + (blockedIndex + 1)}>{paper.points[blockedIndex].locatorLabel ?? paper.blockedLocator}</a> : paper.blockedLocator}</p>}
          {actions?.revise && <p>{copy.blockedRevision}</p>}
        </>}
        {paper.moderationReason && <p>{paper.moderationReason}</p>}
        {(paper.isOwner || paper.canComment) && paper.supersedes && <p><a href={paperHref(locale, { id: paper.supersedes, mine, from: route.from })}>{copy.previousRound}</a></p>}
        <RoundProblems paper={paper} results={results} locale={locale} copy={copy} />
        {(results.size > 0 || Boolean(paper.feedback?.length)) && <div className="paper-progress-links">
          {results.size > 0 && <a href="#paper-plan">{copy.itemResults.replace('{count}', String(results.size)).replace('{total}', String(paper.pointCount))}</a>}
          {Boolean(paper.feedback?.length) && <a href="#paper-feedback">{copy.viewFeedback}</a>}
        </div>}
        {revision === 'loading' && <p role="status">{copy.checkingVersions}</p>}
        {revision === 'unknown' && <p role="alert">{copy.unknownVersion} <a href="#paper-versions">{copy.versions}</a></p>}
        {revision === 'newer' && latest && <p className="paper-progress-links">
          <a href={paperHref(locale, { id: latest.id, from: route.from })}>{copy.newerVersion} <ArrowUpRight size={15} aria-hidden="true" /></a>
          <PaperStatus status={latest.status} copy={copy} />
        </p>}
        {revision && (paper.findingResults?.length || paper.revisionFindings?.length) ?
          <p><a href="#revision-findings">{copy.revisionFindings}</a></p> : null}
        {unresolved.length > 0 && <details className="paper-revise" open={unresolved.length <= 3}>
          <summary>{copy.unresolvedCount.replace('{count}', String(unresolved.length))}</summary>
          <p>{copy.unresolvedRule}</p>
          <ul>{unresolved.map(({ number, label, reason }) => <li key={number}>
            <a href={'#point-' + number}>{copy.itemNumber.replace('{n}', String(number))} · {label}</a>
            <p>{reason}</p>
          </li>)}</ul>
        </details>}
        {!error && revision === 'current' &&
          <CurrentRevision key={paper.id} id={paper.id} locale={locale} copy={copy} comments="#paper-comments" />}
        {!(paper.status === 'changes-requested' && paper.canComment) &&
          (paper.canProposeRevision || (actions?.revise && subject)) && <details className="paper-revise">
          <summary>{paper.canProposeRevision ? copy.proposeRevision : copy.revise}</summary>
          <p>{copy.revisionGuide} <a href={contributionTermsHref(locale)}>{copy.contributionTerms}</a></p>
          {paper.canComment && <a href="#paper-comments">{copy.comments}</a>}
          <PaperSubmission locale={locale} copy={copy} label={paper.canProposeRevision ? copy.proposeRevision : copy.revise} prompt={paperSubmitPrompt(paper.id)} />
        </details>}
        <div className="paper-progress-actions">
          <button className="secondary-button" onClick={reload}>{copy.refresh}</button>
          {observed && <small>{error ? copy.lastKnown : copy.checkedAt} <time dateTime={observed}>{formatEventTime(locale, observed)}</time></small>}
          {actions?.withdraw && subject && <button className="secondary-button" disabled={withdrawing} onClick={withdraw}>{copy.withdraw}</button>}
        </div>
      </PaperProgress>
      <RoundGraph paper={paper} locale={locale} copy={copy} mine={mine} />
      <PaperHistory paper={paper} locale={locale} copy={copy} corrections={paper.canComment &&
        <PublicRoundRecords key={paper.id + refresh + 'comments' + (commentId ?? '')} kind="comments" commentId={commentId} paper={paper} copy={copy} locale={locale} />
      } />
      <p className="paper-attribution-note">{copy.attributionNote}{' '}
        <a href={pageHref(locale, 'story')}>{copy.rulesStory}</a>{' · '}<a href={pageHref(locale, 'leaderboard')}>{copy.rulesLeaderboard}</a>
      </p>
      {paper.supersedes && Boolean(paper.addressedComments?.length) && <section className="paper-records">
        <h2>{copy.addressedCorrections}</h2><ul>{paper.addressedComments?.map(id => <li key={id}>
          <a href={paperHref(locale, { id: paper.supersedes!, commentId: id }) + '#paper-comments'}>{copy.previousCorrection} · <code>{id}</code></a>
        </li>)}</ul>
      </section>}
      {paper.findingResults && <section className="paper-records" id="revision-findings">
        <h2>{copy.revisionFindings}</h2>
        {paper.returnedForMaterials && <p>{copy.returnedForMaterials}</p>}
        {paper.findingResults.length ? <FindingResults findings={paper.findingResults} copy={copy} points={paper.points} />
          : !paper.returnedForMaterials && <p>{copy.noFindingResults}</p>}
      </section>}
      {Boolean(paper.revisionFindings?.length) && <section className="paper-records" id={paper.findingResults ? undefined : 'revision-findings'}>
        <h2>{copy.revisionFindings}</h2>{paper.revisionFindings?.map((finding, index) => <article key={index}>
          <p>{finding.coverage}</p><ul>{finding.checks.map(check => <li key={check.locator}><strong>{check.locatorLabel ?? check.locator}</strong> · {check.evidence}</li>)}</ul>
          {finding.objectionResponse && <p>{copy.objectionResponse} · {finding.objectionResponse}</p>}
        </article>)}<p>{copy.roundLevelReview}</p>
      </section>}
      <PaperInventory paper={paper} results={results} locale={locale} copy={copy} route={route} hash={hash} />
      {paper.feedback?.map((report, i) => <details key={i} id={i === 0 ? 'paper-feedback' : undefined}><summary>{copy.feedback} {i + 1}</summary>
        <p>{report.coverage}</p>{report.checks.map(check => <div key={check.locator}>
          <p><strong>{check.locatorLabel ?? check.locator}</strong> · {check.evidence}</p>
          {check.disposition && <><p>{copy['kind-' + check.disposition.kind]} · {check.disposition.reason}</p>
            {check.disposition.target && <ResultTarget kind={check.disposition.kind} target={check.disposition.target} locale={locale}
              points={paper.points} disposition={check.disposition} copy={copy} />}
            <p>{check.disposition.searchEvidence}</p></>}
        </div>)}</details>)}
      {paper.canComment && <PublicRoundRecords key={paper.id + refresh + 'versions'} kind="versions" paper={paper} copy={copy} locale={locale} onLatest={setLatest} />}
      {subject && paper.canReportConcern && <section id="paper-concern" aria-label={copy.raiseConcern}>
        <ReportForm endpoint={endpoint + '/concerns'} subject={subject} copy={copy} />
      </section>}
    </>}
    {!paper && error && <button className="secondary-button" onClick={reload}>{copy.retry}</button>}
  </>
}

export default function PapersPage({ locale, account, route, hash }: {
  locale: Locale; account: BrowserAccount; route: PaperRoute | null; hash: string
}) {
  const copy = catalogs[locale] ?? en
  const id = route?.id
  const mine = Boolean(route?.mine)
  const nominations = route?.nominations
  const subject = account.session?.user?.subject ?? null
  const href = paperHref(locale, {})
  const rounds = route?.directory?.view === 'rounds'
  const reader = account.checkingSession || account.leaving || account.error ? null : subject
  useLayoutEffect(() => {
    if (!id && !mine && hash) document.getElementById(hash.slice(1))?.scrollIntoView({ block: 'start' })
  }, [id, mine, hash])
  if (!route) return <main className="shell papers-page"><a className="back-link" href={href}>← {copy.back}</a><p role="alert">{copy.not_found}</p></main>
  if (route.tree) return <main className="shell papers-page">
    <TreeReader route={route.tree} locale={locale} copy={copy} />
  </main>
  if (route.directory?.view === 'work') return <main className="shell papers-page">
    <WorkDetail route={route.directory} locale={locale} copy={copy} subject={reader} />
  </main>
  const checking = account.checkingSession && !!subject
  const privateView = (account.checkingSession && !subject) || account.leaving ? <p role="status">{copy.loading}</p>
    : account.error ? <p role="alert">{copy.unavailable} <button className="secondary-button" onClick={account.refresh}>{copy.retry}</button></p>
    : !subject ? <p><a href={pageHref(locale, 'account')}>{nominations ? copy.nominationLogin : copy.signInPapers}</a></p> : null
  if (route.draft) return <main className="shell papers-page" hidden={checking}>
    {privateView ?? (subject && <Suspense fallback={<p role="status">{copy.loading}</p>}>
      <PaperEditor key={JSON.stringify([subject, route.draft])} subject={subject} locale={locale} copy={copy} route={route.draft} />
    </Suspense>)}
  </main>
  if (id) return <main className="shell papers-page" hidden={checking}>{mine && privateView ? privateView :
    <Detail key={JSON.stringify([id, subject])} locale={locale} subject={subject} id={id} route={route} hash={hash} copy={copy} />}</main>
  return <main className="shell papers-page" hidden={(mine || !!nominations) && checking}>
    {mine && <a className="back-link" href={pageHref(locale, 'account')}>← {copy.backToAccount}</a>}
    <header className="paper-catalog-heading">
      <div><h1>{nominations ? copy.nominations : mine ? copy.mine : copy.heading}</h1>
        {nominations ? <p>{copy.nominationIntro}</p> : !mine && <p>{copy.catalogIntro}</p>}</div>
      <div className="paper-entry-links">
        <a href={paperHref(locale, { draft: {} })}><BookOpenText size={17} aria-hidden="true" />{copy.drafts}</a>
        <a href={mine || nominations ? href + '#paper-submit' : '#paper-submit'}><FilePenLine size={17} aria-hidden="true" />{copy.submitPrompt}</a>
        <a href={mine || nominations ? href + '#paper-review' : '#paper-review'}><ListChecks size={17} aria-hidden="true" />{copy.reviewPrompt}</a>
      </div>
    </header>
    <nav className="paper-directory-nav" aria-label={copy.paperNavigation}>
      <a href={href} aria-current={!mine && !rounds && !nominations ? 'page' : undefined}><Library size={16} aria-hidden="true" />{copy.worksTab}</a>
      <a href={paperHref(locale, { directory: { view: 'rounds' } })} aria-current={rounds ? 'page' : undefined}><Activity size={16} aria-hidden="true" />{copy.roundsTab}</a>
      <a href={paperHref(locale, { mine: true })} aria-current={mine ? 'page' : undefined}><UserRound size={16} aria-hidden="true" />{copy.mine}</a>
      <a href={paperHref(locale, { nominations: 'open' })} aria-current={nominations ? 'page' : undefined}><NotebookPen size={16} aria-hidden="true" />{copy.nominations}</a>
    </nav>
    {nominations ? privateView ?? (subject && <Suspense fallback={<p role="status">{copy.loading}</p>}>
      <PaperNominations key={subject} subject={subject} locale={locale} view={nominations} copy={copy} refreshSession={account.refresh} />
    </Suspense>) : mine ? privateView ?? (subject && <PersonalList key={subject} subject={subject} locale={locale}
      copy={copy} hash={hash} checking={checking} onAccessChange={account.refresh} />)
      : route.directory?.view === 'rounds' ? <RoundCatalog route={route.directory} locale={locale} copy={copy} />
      : <WorkCatalog route={route.directory ?? { view: 'works' }} locale={locale} copy={copy} subject={reader} />}
    {!mine && !nominations && <PaperRules locale={locale} copy={copy} />}
    {!mine && !nominations && <section className="contribution-terms" aria-labelledby="contribution-terms">
      <h2 id="contribution-terms" tabIndex={-1}>{copy.contributionTerms}</h2>
      <p>{copy.contributionSummary}</p>
      <details open={hash === '#contribution-terms'}>
        <summary>{copy.fullAgreement}</summary>
        <p>{copy.topicTaskTerms}</p>
        <ResearchAgreement locale={locale} />
        <p>{copy.grantTerms}{' '}<a href={ccBy}>{copy.licenseText}</a></p>
        <p>{copy.reuseTerms}</p>
        <p>{copy.creditTerms}</p>
        <p>{copy.sourceTerms}</p>
      </details>
    </section>}
    {!mine && !nominations && <div className="paper-catalog-actions">
      <section className="paper-skill-panel" id="paper-submit" aria-labelledby="paper-submit-title">
        <h2 id="paper-submit-title">{copy.submitPrompt}</h2>
        <p>{copy.submitHint}</p>
        <p><a href={href + '#work-query'}>{copy.searchWorks}</a> · <a href="#contribution-terms">{copy.contributionTerms}</a> · <a href={paperHref(locale, { mine: true })}>{copy.mine}</a></p>
        <PaperSubmission locale={locale} copy={copy} label={copy.submitPrompt} prompt={paperSubmitPrompt()} />
      </section>
      <section className="paper-skill-panel" id="paper-review" aria-labelledby="paper-review-title">
        <h2 id="paper-review-title">{copy.reviewPrompt}</h2>
        <p>{copy.reviewHint}</p>
        <SkillInvocation locale={locale} label={copy.reviewPrompt} prompt={paperReviewPrompt} />
      </section>
    </div>}
  </main>
}
