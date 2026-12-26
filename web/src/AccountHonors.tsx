import { outsideBoardCounts } from './leaderboard'
import { useCallback, useEffect, useState } from 'react'
import {
  ArrowRight, Award, BookCheck, CircleCheck, CircleDashed, Globe, Lock, Orbit, RefreshCw, ShieldCheck, VenetianMask,
} from 'lucide-react'
import {
  ALL_MILESTONE_KINDS, accountChannelName, honorEvidenceHref, paperEvidenceHref, readAccountHonors, signInHref,
  type AccountHonors as Honors, type AccountHonorsResult, type HonorRestriction, type MilestoneVisibility, type PaperHonors, type ProofHonors,
} from './account'
import { contributorLinkAllowed } from './browserPolicy.ts'
import { fillTemplate } from './DiscoveryInscription'
import { EdgeBreakdown } from './EdgeBreakdown'
import { edgeTotal } from './knowledgeEdges'
import { contributorHref, formatEventTime, pageHref, validGitHubId, type Locale } from './locale'
import { messages } from './messages'
import { paperHref } from './paperRoutes'
import { catalogHref, problemHref, shortSha } from './problems'
import { ShareHonorBar } from './ShareHonorBar'
import { buildAccountContributorSubject } from './trophyCard'
import './honors.css'

type Copy = Record<string, string>
type GitHubIdentity = { githubId: string; login: string } | null
const visibilityIcons = { public_named: Globe, public_pseudonymous: VenetianMask, private_only: Lock } as const satisfies Record<MilestoneVisibility, unknown>

// Reads the signed-in account's honors. A result shows only for the read that
// produced it: a new binding revision, a returning or restored tab, another tab's
// account change, or a retry hides the previous private summary in the same
// render, and the page shows loading until the new read returns.
function useAccountHonors(subject: string, bindingRevision = 0) {
  const [attempt, setAttempt] = useState(0)
  const [loaded, setLoaded] = useState<{ subject: string; revision: number; attempt: number; result: AccountHonorsResult; readAt: number } | null>(null)
  const reload = useCallback(() => setAttempt(value => value + 1), [])

  useEffect(() => {
    const request = new AbortController()
    void readAccountHonors(request.signal, subject).then(result => {
      if (!request.signal.aborted) setLoaded({ subject, revision: bindingRevision, attempt, result, readAt: Date.now() })
    })
    return () => request.abort()
  }, [subject, bindingRevision, attempt])

  useEffect(() => {
    let channel: BroadcastChannel | null = null
    try { channel = new BroadcastChannel(accountChannelName) } catch { /* Visibility also rereads the summary. */ }
    if (channel) channel.onmessage = reload
    const visible = () => { if (document.visibilityState === 'visible') reload() }
    const restored = (event: PageTransitionEvent) => { if (event.persisted) reload() }
    document.addEventListener('visibilitychange', visible)
    window.addEventListener('pageshow', restored)
    return () => {
      channel?.close()
      document.removeEventListener('visibilitychange', visible)
      window.removeEventListener('pageshow', restored)
    }
  }, [reload])

  const result = loaded?.subject === subject && loaded.revision === bindingRevision && loaded.attempt === attempt
    ? loaded.result : null
  return { result, retry: reload, readAt: loaded?.readAt }
}

function HonorsProblem({ result, copy, locale, retry }: {
  result: Exclude<AccountHonorsResult, { status: 'ok' }>; copy: Copy; locale: Locale; retry: () => void
}) {
  if (result.status === 'signed_out') return <div className="honors-state">
    <p role="alert">{copy.honorsSignedOut}</p>
    <a className="primary-button" href={signInHref(locale)}>{copy.signIn}</a>
  </div>
  return <div className="honors-state">
    <p role="alert">{result.status === 'changed' ? copy.honorsChanged : copy.honorsError}</p>
    <button type="button" className="secondary-button" onClick={retry}>
      <RefreshCw size={15} aria-hidden="true" />{result.status === 'changed' ? copy.honorsRefresh : copy.contributionsRetry}
    </button>
  </div>
}

function Counts({ items, locale }: { items: readonly (readonly [string, number])[]; locale: Locale }) {
  const number = new Intl.NumberFormat(locale)
  return <dl className="honors-counts">
    {items.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{number.format(value)}</dd></div>)}
  </dl>
}

function RestrictionDetails({ restriction, locale, copy }: { restriction: HonorRestriction; locale: Locale; copy: Copy }) {
  const until = formatEventTime(locale, restriction.until)
  if (restriction.status === 'normal' || (!restriction.reason && !until)) return null
  return <p>{restriction.reason} {until && restriction.until
    && fillTemplate(copy.standingUntil, 'date', <time dateTime={restriction.until}>{until}</time>)}</p>
}

function ProofCard({ proofs, githubIdentity, locale, copy }: {
  proofs: ProofHonors; githubIdentity: GitHubIdentity; locale: Locale; copy: Copy
}) {
  const board = messages(locale, 'leaderboard')
  const latest = proofs.latestEvidence
  const latestTime = formatEventTime(locale, latest?.verifiedAt)
  // The GitHub ID comes from the same honors read as the counts, so the link never
  // pairs one binding's totals with another binding's public profile.
  const { githubId } = proofs
  const profile = proofs.linked && githubId !== undefined
    && contributorLinkAllowed(validGitHubId(githubId), proofs.acceptedSolutions > 0)
  // Only public, named first solutions are shared, and only when the confirmed
  // binding matches the GitHub ID of this honors read.
  const shareSubject = buildAccountContributorSubject(proofs, githubIdentity, locale)
  return <article className="honors-card" aria-labelledby="proof-honors-heading">
    <h3 id="proof-honors-heading" tabIndex={-1}><BookCheck size={17} aria-hidden="true" />{copy.proofHonorsTitle}</h3>
    <Counts locale={locale} items={[
      [copy.proofVerifiedPrs, proofs.verifiedPullRequests],
      [board.totalAccepted, proofs.acceptedSolutions],
      [board.formalizations, proofs.formalizations],
      [board.openResolutions, proofs.openResolutions],
      ...outsideBoardCounts(proofs).map(([label, value]) => [board[label], value] as const),
      [board.summaryProved, proofs.proved],
      [board.summaryDisproved, proofs.disproved],
    ]} />
    {latest && <p className="honors-latest">
      {latest.problemId
        ? <a href={problemHref(locale, latest.problemId) + (latest.verdict === 'proved' ? '#proofs' : '#disproofs')}>
          {copy.proofLatest.replace('{number}', latest.pullRequestNumber)}</a>
        : <span>{copy.proofLatest.replace('{number}', latest.pullRequestNumber)}</span>}
      {latestTime && <time dateTime={latest.verifiedAt}>{latestTime}</time>}
      <code title={latest.proofSha}>{shortSha(latest.proofSha)}</code>
    </p>}
    {profile ? <a className="primary-button honors-profile-link" href={contributorHref(locale, githubId)}>
      <Award size={15} aria-hidden="true" />{copy.proofProfileLink}<ArrowRight size={15} aria-hidden="true" />
    </a> : proofs.acceptedSolutions === 0 && <p className="honors-card-note">{copy.proofProfilePending}</p>}
    {shareSubject && <div className="honors-share">
      <ShareHonorBar variant="compact" subject={shareSubject} />
      <p className="honors-share-privacy"><ShieldCheck size={13} aria-hidden="true" />{copy.proofShareNote}</p>
    </div>}
  </article>
}

// Accepted charting rounds and corrections: the edges they verified and the latest receipt.
function ChartingCard({ papers, locale, copy }: { papers: PaperHonors; locale: Locale; copy: Copy }) {
  const latest = papers.latestEvidence
  const href = latest ? paperEvidenceHref(locale, latest) : null
  const when = formatEventTime(locale, latest?.at)
  const label = latest && copy['paperLatest-' + latest.role]
  return <article className="honors-card" aria-labelledby="charting-honors-heading">
    <h3 id="charting-honors-heading" tabIndex={-1}><Orbit size={17} aria-hidden="true" />{copy.chartingHonorsTitle}</h3>
    <Counts locale={locale} items={[
      [copy.paperAccepted, papers.acceptedRounds],
      [copy.paperCorrections, papers.creditedCorrections],
      [copy.paperSubmitted, papers.submittedRounds],
      [copy.paperReviews, papers.independentReviews],
      [copy.paperObjections, papers.confirmedObjections],
    ]} />
    {papers.chartedEdges && <>
      <EdgeBreakdown counts={papers.chartedEdges} locale={locale} />
      <p className="honors-card-note">{copy.footprintEdgesNote}</p>
    </>}
    {latest && <p className="honors-latest">
      {href ? <a href={href}>{label}</a> : <span>{label}</span>}
      {latest.title && <span className="honors-latest-title">{latest.title}</span>}
      {latest.locator && <code translate="no">{latest.locator}</code>}
      {when && latest.at && <time dateTime={latest.at}>{when}</time>}
    </p>}
  </article>
}

type PrimaryAction = 'cases' | 'tasks' | 'mine'

function PaperActions({ locale, copy, primary }: { locale: Locale; copy: Copy; primary?: PrimaryAction }) {
  const mine = paperHref(locale, { mine: true })
  const links = {
    mine: [mine, copy.paperMine],
    tasks: [mine + '#assignment-heading', copy.taskLink],
    balance: [mine + '#submission-balance', copy.activityBalanceLink],
    cases: [mine + '#paper-cases', copy.casesLink],
    activity: [pageHref(locale, 'account/agent-activity'), copy.activityTitle],
  }
  return <>
    {primary && <a className="primary-button" href={links[primary][0]}>
      {links[primary][1]}<ArrowRight size={16} aria-hidden="true" />
    </a>}
    <div className="honors-card-links">
      {Object.entries(links).map(([key, [href, label]]) => key !== primary && <a key={key} href={href}>{label}</a>)}
    </div>
  </>
}

function CurrentStanding({ papers, locale, copy, readAt }: {
  papers: PaperHonors; locale: Locale; copy: Copy; readAt?: number
}) {
  const { activeAssignments, nextAssignmentExpiresAt, openAppeals, activeCases, restriction } = papers
  const number = new Intl.NumberFormat(locale)
  const restricted = restriction.status !== 'normal'
  const claimed = copy.taskClaimed.replace('{count}', number.format(activeAssignments))
  const [primary, title]: [PrimaryAction, string] = restricted ? ['cases', copy['standing-' + restriction.status]]
    : activeAssignments ? ['tasks', claimed]
    : openAppeals ? ['cases', copy.appealsOpen.replace('{count}', number.format(openAppeals))]
    : activeCases ? ['cases', copy.casesOpen.replace('{count}', number.format(activeCases))]
    : ['mine', copy.taskNone]
  const expiry = activeAssignments ? formatEventTime(locale, nextAssignmentExpiresAt) : null
  return <section className="overview-standing" aria-labelledby="honors-standing-heading" data-status={restriction.status}>
    <header>
      <h2 id="honors-standing-heading" tabIndex={-1}>{title}</h2>
      <RestrictionDetails restriction={restriction} locale={locale} copy={copy} />
      {restricted && activeAssignments > 0 && <p>{claimed}</p>}
      {expiry && nextAssignmentExpiresAt && <p>
        {fillTemplate(copy.paperNextExpiry, 'date', <time dateTime={nextAssignmentExpiresAt}>{expiry}</time>)}
        {readAt && Date.parse(nextAssignmentExpiresAt) <= readAt ? ' · ' + copy.taskCheckDeadline : null}
      </p>}
    </header>
    <PaperActions locale={locale} copy={copy} primary={primary} />
    <div id="paper-honors-heading" tabIndex={-1} className="honors-balance">
      {!restricted && <span><ShieldCheck size={16} aria-hidden="true" />{copy['standing-normal']}</span>}
      <dl aria-label={copy.paperHonorsTitle}>
        <div><dt>{copy.paperCredits}</dt><dd>{number.format(papers.credits)}</dd></div>
        <div><dt>{copy.paperPendingLimit}</dt><dd>{number.format(papers.pendingLimit)}</dd></div>
        <div><dt>{copy.paperCases}</dt><dd>{number.format(activeCases)}</dd></div>
        <div><dt>{copy.paperAppeals}</dt><dd>{number.format(openAppeals)}</dd></div>
      </dl>
    </div>
  </section>
}

function Footprint({ honors, locale, copy }: { honors: Honors; locale: Locale; copy: Copy }) {
  const { proofs, papers } = honors
  const details = pageHref(locale, 'account/contributions')
  const number = new Intl.NumberFormat(locale)
  const empty = !proofs.verifiedPullRequests && !papers.acceptedRounds && !papers.creditedCorrections && !honors.milestones.length
  return <section className="honors-footprint" aria-labelledby="honors-footprint-heading">
    <header id="honors-permanent-heading" tabIndex={-1}>
      <h2 id="honors-footprint-heading" tabIndex={-1}>{copy.footprintTitle}</h2>
      <a href={details}>{copy.footprintDetails}<ArrowRight size={14} aria-hidden="true" /></a>
    </header>
    <dl>
      {proofs.linked ? <>
        <div><dt><a href={details + '#account-contributions-heading'}>{copy.footprintProofs}</a></dt><dd>{number.format(proofs.verifiedPullRequests)}</dd></div>
        <div><dt>{copy.footprintFirst}</dt><dd>{number.format(proofs.acceptedSolutions)}</dd></div>
      </> : <div><dt>{copy.proofHonorsTitle}</dt><dd>
        <a href={pageHref(locale, 'account/settings') + '#github-heading'}>{copy.footprintLinkGitHub}</a>
      </dd></div>}
      <div><dt>{copy.footprintRounds}</dt><dd>{number.format(papers.acceptedRounds)}</dd></div>
      <div><dt>{copy.footprintCorrections}</dt><dd>{number.format(papers.creditedCorrections)}</dd></div>
      {papers.chartedEdges && <div>
        <dt><a href={details + '#charting-honors-heading'}>{copy.footprintEdges}</a></dt>
        <dd>{number.format(edgeTotal(papers.chartedEdges))}</dd>
      </div>}
    </dl>
    {empty && <div className="honors-card-links">
      <a href={catalogHref(locale, { q: '', tags: [{ category: 'status', key: 'unproved' }] })}>{copy.browseUnproved}</a>
      <a href={paperHref(locale, {}) + '#paper-submit'}>{copy.learnPaperSubmission}</a>
    </div>}
  </section>
}

function MilestoneOverview({ honors, locale, copy }: { honors: Honors; locale: Locale; copy: Copy }) {
  const earned = new Map(honors.milestones.map(milestone => [milestone.kind, milestone]))
  return <section className="overview-milestones" aria-labelledby="honors-milestones-heading">
    <h2 id="honors-milestones-heading" tabIndex={-1}>{copy.milestonesTitle} <span>{earned.size}/{ALL_MILESTONE_KINDS.length}</span></h2>
    {Object.entries(visibilityIcons).map(([visibility, Icon]) => <div key={visibility}>
      <h3><Icon size={16} aria-hidden="true" />{copy['visibility-' + visibility]}</h3>
      <ul>{ALL_MILESTONE_KINDS.filter(item => item.visibility === visibility).map(({ kind, visibility }) => {
        const record = earned.get(kind)
        const receipt = record?.evidence && honorEvidenceHref(locale, record.evidence, visibility)
        const Mark = record ? CircleCheck : CircleDashed
        const label = <><Mark size={16} aria-hidden="true" /><span><span>{copy['milestone-' + kind]}</span>
          <small>{!record ? copy.milestonePending : record.at ? copy.milestoneConfirmed : copy.milestoneUndated}</small>
        </span></>
        return <li key={kind} data-earned={Boolean(record)}>
          {receipt ? <a href={receipt}>{label}</a> : label}
        </li>
      })}</ul>
    </div>)}
  </section>
}

export function AccountOverview({ honors, locale, readAt }: { honors: Honors; locale: Locale; readAt?: number }) {
  const copy = messages(locale, 'account')
  return <>
    <CurrentStanding papers={honors.papers} locale={locale} copy={copy} readAt={readAt} />
    <Footprint honors={honors} locale={locale} copy={copy} />
    <MilestoneOverview honors={honors} locale={locale} copy={copy} />
  </>
}

function Milestones({ honors, locale, copy }: { honors: Honors; locale: Locale; copy: Copy }) {
  const earned = new Map(honors.milestones.map(milestone => [milestone.kind, milestone]))
  return <section className="honors-milestones" aria-labelledby="milestone-details-heading">
    <h3 id="milestone-details-heading">{copy.milestonesTitle}</h3>
    <p className="honors-card-note">{copy.milestonesIntro}</p>
    <ol className="honors-milestone-grid">
      {ALL_MILESTONE_KINDS.map(({ kind, visibility }) => {
        const record = earned.get(kind)
        const at = record?.at ?? undefined
        const date = formatEventTime(locale, at)
        const Visibility = visibilityIcons[visibility]
        const name = copy['milestone-' + kind]
        const receipt = record?.evidence ? honorEvidenceHref(locale, record.evidence, visibility) : null
        return <li key={kind} className="honors-milestone" data-earned={record ? 'true' : 'false'}>
          <span className="honors-milestone-mark">
            {record ? <CircleCheck size={18} aria-hidden="true" /> : <CircleDashed size={18} aria-hidden="true" />}
          </span>
          <div className="honors-milestone-body">
            <h4>{name}</h4>
            <p className="honors-milestone-status">
              {!record ? copy.milestonePending
                : date && at ? fillTemplate(copy.milestoneEarned, 'date', <time dateTime={at}>{date}</time>)
                : copy.milestoneUndated}
            </p>
            {!record && <p className="honors-milestone-hint">{copy['milestoneHint-' + kind]}</p>}
            {receipt && <a className="honors-milestone-evidence" href={receipt}>
              <span>{copy.milestoneEvidence}<span className="visually-hidden"> · {name}</span>
                {record?.evidence?.title && <span className="honors-milestone-evidence-title"> · {record.evidence.title}</span>}
              </span>
              <ArrowRight size={13} aria-hidden="true" />
            </a>}
            <span className="honors-visibility" data-visibility={visibility}>
              <Visibility size={12} aria-hidden="true" />{copy['visibility-' + visibility]}
            </span>
          </div>
        </li>
      })}
    </ol>
  </section>
}

// The signed-in account's proof and paper honors. Mount it with key={subject}.
// githubIdentity is the confirmed binding; sharing needs it to match the honors read.
export function AccountHonors({ view, locale, subject, bindingRevision, githubIdentity = null, verifySession }: {
  view: 'overview' | 'contributions'; locale: Locale; subject: string; bindingRevision: number; githubIdentity?: GitHubIdentity; verifySession?: () => void
}) {
  const copy = messages(locale, 'account')
  const { result, retry, readAt } = useAccountHonors(subject, bindingRevision)
  // A 401 or 409 may mean the browser session itself changed; let the account shell recheck it.
  useEffect(() => {
    if (result?.status === 'signed_out' || result?.status === 'changed') verifySession?.()
  }, [result, verifySession])

  const state = !result ? <p role="status" className="honors-card-note">{copy.honorsLoading}</p>
    : result.status !== 'ok' ? <HonorsProblem result={result} copy={copy} locale={locale} retry={retry} /> : null
  if (view === 'overview') return <section id="account-honors-heading" tabIndex={-1}
    className="account-overview" aria-label={copy.honorsTitle} aria-busy={!result}>
    {result?.status === 'ok' ? <AccountOverview honors={result.honors} locale={locale} readAt={readAt} />
      : <>{state}<PaperActions copy={copy} locale={locale} /></>}
  </section>
  return <section className="honors-hub" aria-labelledby="honors-detail-heading" aria-busy={!result}>
    <header className="honors-hub-heading">
      <h2 id="honors-detail-heading"><Award size={19} aria-hidden="true" />{copy.honorsPermanentTitle}</h2>
      <p>{copy.honorsPermanentIntro}</p>
    </header>
    {state}
    {result?.status === 'ok' && <>
      <div className="honors-summary">
        {result.honors.proofs.linked && <ProofCard proofs={result.honors.proofs} githubIdentity={githubIdentity} locale={locale} copy={copy} />}
        <ChartingCard papers={result.honors.papers} locale={locale} copy={copy} />
      </div>
      <Milestones honors={result.honors} locale={locale} copy={copy} />
    </>}
  </section>
}

export function PaperParticipation({ locale, subject, hidden }: { locale: Locale; subject: string; hidden: boolean }) {
  const copy = messages(locale, 'account')
  const board = messages(locale, 'leaderboard')
  const { result, retry } = useAccountHonors(subject)
  const number = new Intl.NumberFormat(locale)
  const papers = result?.status === 'ok' ? result.honors.papers : null
  return <section id="my-paper-participation" hidden={hidden} aria-labelledby="my-paper-heading" aria-busy={!result}>
    <header>
      <h2 id="my-paper-heading">{board.myPapers}</h2>
      <span className="honors-visibility" data-visibility="private_only">
        <Lock size={13} aria-hidden="true" />{copy['visibility-private_only']}
      </span>
      <a href={pageHref(locale, 'account/agent-activity')}>{board.paperDetails}<ArrowRight size={14} aria-hidden="true" /></a>
    </header>
    {!result ? <p role="status" className="honors-card-note">{copy.honorsLoading}</p>
      : result.status !== 'ok' ? <HonorsProblem result={result} copy={copy} locale={locale} retry={retry} />
      : papers && <dl className="honors-strip-counts">
        <div><dt>{copy.paperCredits}</dt><dd>{number.format(papers.credits)}</dd></div>
        <div><dt>{copy.paperSubmitted}</dt><dd>{number.format(papers.submittedRounds)}</dd></div>
        <div><dt>{copy.paperAccepted}</dt><dd>{number.format(papers.acceptedRounds)}</dd></div>
        <div><dt>{copy.paperCorrections}</dt><dd>{number.format(papers.creditedCorrections)}</dd></div>
        <div><dt>{copy.paperReviews}</dt><dd>{number.format(papers.independentReviews)}</dd></div>
        <div><dt>{copy.paperObjections}</dt><dd>{number.format(papers.confirmedObjections)}</dd></div>
      </dl>}
  </section>
}

// A compact paper standing summary for the activity page. Mount it with key={subject}.
export function PaperStandingStrip({ locale, subject }: { locale: Locale; subject: string }) {
  const copy = messages(locale, 'account')
  const { result, retry } = useAccountHonors(subject)
  const number = new Intl.NumberFormat(locale)
  const papers = result?.status === 'ok' ? result.honors.papers : null
  return <section className="honors-strip" aria-labelledby="paper-standing-heading" aria-busy={!result}>
    <h2 id="paper-standing-heading" className="engraved-label">{copy.standingTitle}</h2>
    {!result ? <p role="status" className="honors-card-note">{copy.honorsLoading}</p>
      : result.status !== 'ok' ? <HonorsProblem result={result} copy={copy} locale={locale} retry={retry} />
      : papers && <>
        <dl className="honors-strip-counts">
          <div><dt>{copy.paperCredits}</dt><dd>{number.format(papers.credits)}</dd></div>
          <div><dt>{copy.paperPendingLimit}</dt><dd>{number.format(papers.pendingLimit)}</dd></div>
          <div><dt>{copy.paperAssignments}</dt><dd>{number.format(papers.activeAssignments)}</dd></div>
          <div><dt>{copy.paperAppeals}</dt><dd>{number.format(papers.openAppeals)}</dd></div>
        </dl>
        <div className="honors-standing" data-status={papers.restriction.status}>
          <strong>{copy['standing-' + papers.restriction.status]}</strong>
          <RestrictionDetails restriction={papers.restriction} locale={locale} copy={copy} />
        </div>
      </>}
    <div className="honors-card-links">
      <a href={paperHref(locale, { mine: true }) + '#submission-balance'}>{copy.activityBalanceLink}<ArrowRight size={14} aria-hidden="true" /></a>
      <a href={paperHref(locale, { mine: true }) + '#paper-cases'}>{copy.casesLink}<ArrowRight size={14} aria-hidden="true" /></a>
      <a href={pageHref(locale, 'account')}>{copy.standingBack}<ArrowRight size={14} aria-hidden="true" /></a>
    </div>
  </section>
}
