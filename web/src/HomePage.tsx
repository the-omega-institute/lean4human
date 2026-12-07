import { useEffect, useRef, useState } from 'react'
import { ArrowRight, Award, BookOpen, Pickaxe, ScanLine, ScrollText, TrendingUp } from 'lucide-react'
import { pageHref } from './locale'
import type { Locale } from './locale'
import { OriginByline, ProblemContext, ProblemTags, TagIcon } from './ProblemContext'
import { messages } from './messages'
import { VoteButton, VoteCount } from './ProblemVote'
import { allProblems, catalogHref, problemHref, proofStatuses, readCatalogOverview, readVerifiedExample } from './problems'
import type { CatalogOverview, ProblemSummary, ProofStatus } from './problems'
import { ProblemVoteError, readHotProblems, voteForProblem } from './hotProblems'
import type { HotProblem } from './hotProblems'
import { HeroInscriptionPlate, InlineInscriptionBadge } from './DiscoveryInscription'
import type { BrowserAccount } from './useBrowserAccount'
import './home.css'

type FeedRequest = { locale: Locale; subject: string | null; revision: number }
type Settled = 'proved' | 'disproved'
// undefined while loading, null when the catalog has no example with this result.
type Example = ProblemSummary | null | undefined | 'error'

function statusHref(locale: Locale, ...statuses: ProofStatus[]) {
  return catalogHref(locale, { ...allProblems, tags: statuses.map(key => ({ category: 'status' as const, key })) })
}

function useVerifiedExample(locale: Locale, status: Settled) {
  const [attempt, setAttempt] = useState(0)
  const [loaded, setLoaded] = useState<{ locale: Locale; attempt: number; example: Exclude<Example, undefined> }>()
  useEffect(() => {
    const request = new AbortController()
    void readVerifiedExample(locale, status, request.signal).then(
      example => { if (!request.signal.aborted) setLoaded({ locale, attempt, example }) },
      () => { if (!request.signal.aborted) setLoaded({ locale, attempt, example: 'error' }) },
    )
    return () => request.abort()
  }, [locale, status, attempt])
  const example: Example = loaded?.locale === locale && loaded.attempt === attempt ? loaded.example : undefined
  return { example, retry: () => setAttempt(value => value + 1) }
}

// Show the most recent named inscription; fall back to the most recent receipt.
// Wait for both results so the hero does not switch specimens after rendering one.
function heroSpecimen(examples: Example[]): Example {
  if (examples.includes(undefined)) return undefined
  const inscribed = examples.filter((example): example is ProblemSummary => typeof example === 'object' && Boolean(example?.inscription))
  const rank = (example: ProblemSummary) => [example.inscription!.author ? 1 : 0, Date.parse(example.inscription!.verifiedAt)]
  inscribed.sort((left, right) => {
    const [a, b] = [rank(left), rank(right)]
    return b[0] - a[0] || b[1] - a[1]
  })
  if (inscribed.length) return inscribed[0]
  return examples.includes('error') ? 'error' : null
}

function VerifiedExample({ locale, status, example, retry }: { locale: Locale; status: Settled; example: Example; retry: () => void }) {
  const copy = messages(locale, 'home')
  const statusText = messages(locale, 'problems')[status]
  if (example === null) return null
  if (example === undefined) return <li role="status">{copy.loadingExample.replace('{status}', statusText)}</li>
  if (example === 'error') return <li role="alert">
    {copy.exampleError.replace('{status}', statusText)}{' '}
    <button type="button" className="home-retry" onClick={retry}>{copy.retry}</button>
  </li>

  return <li className="home-example">
    <a className="home-problem-title" href={problemHref(locale, example.problemId)}>{example.title}</a>
    <OriginByline locale={locale} origin={example.literature?.origin} articleHref={problemHref(locale, example.problemId)} />
    <InlineInscriptionBadge locale={locale} status={example.status} inscription={example.inscription} />
    <ProblemContext literature={example.literature} locale={locale} status={example.status} />
    <ProblemTags locale={locale} tags={example.tags} literature={example.literature} />
  </li>
}

function VerifiedExamples({ locale, proved, disproved }: {
  locale: Locale; proved: ReturnType<typeof useVerifiedExample>; disproved: ReturnType<typeof useVerifiedExample>
}) {
  const copy = messages(locale, 'home')
  const problemCopy = messages(locale, 'problems')
  return <section className="home-examples" aria-labelledby="examples-heading">
    <div className="home-section-title"><Award size={18} aria-hidden="true" /><h2 id="examples-heading">{copy.examples}</h2></div>
    <p className="home-section-note">{copy.examplesIntro}</p>
    <ul className="home-example-list">
      <VerifiedExample locale={locale} status="proved" example={proved.example} retry={proved.retry} />
      <VerifiedExample locale={locale} status="disproved" example={disproved.example} retry={disproved.retry} />
    </ul>
    <p className="home-no-examples">{copy.noExamples}</p>
    <nav className="home-collections" aria-label={copy.browseStatus}>
      <a href={catalogHref(locale, allProblems)}><BookOpen size={15} aria-hidden="true" />{problemCopy.all}</a>
      {proofStatuses.map(status => <a key={status} href={statusHref(locale, status)}>
        <TagIcon category="status" tagKey={status} />{problemCopy[status]}
      </a>)}
    </nav>
  </section>
}

export function LedgerTelemetry({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'home')
  const problemCopy = messages(locale, 'problems')
  const [attempt, setAttempt] = useState(0)
  const [loaded, setLoaded] = useState<{ attempt: number; overview: CatalogOverview | 'error' }>()
  useEffect(() => {
    const request = new AbortController()
    void readCatalogOverview(request.signal).then(
      overview => { if (!request.signal.aborted) setLoaded({ attempt, overview }) },
      () => { if (!request.signal.aborted) setLoaded({ attempt, overview: 'error' }) },
    )
    return () => request.abort()
  }, [attempt])
  const overview = loaded?.attempt === attempt ? loaded.overview : undefined

  if (overview === 'error') return <p className="home-ledger-unavailable" role="status">
    {copy.ledgerUnavailable} <button type="button" className="home-retry" onClick={() => setAttempt(value => value + 1)}>{copy.retry}</button>
  </p>

  const number = new Intl.NumberFormat(locale)
  const stats = [
    { key: 'unprovedProblems', label: copy.statOpen, href: statusHref(locale, 'unproved'), icon: <TagIcon category="status" tagKey="unproved" /> },
    { key: 'provedProblems', label: problemCopy.verdictProved, href: statusHref(locale, 'proved'), icon: <TagIcon category="status" tagKey="proved" /> },
    { key: 'disprovedProblems', label: problemCopy.verdictDisproved, href: statusHref(locale, 'disproved'), icon: <TagIcon category="status" tagKey="disproved" /> },
    { key: 'inscribedDiscoverers', label: copy.statDiscoverers, href: statusHref(locale, 'proved', 'disproved'), icon: <Award className="home-stat-award" size={15} aria-hidden="true" /> },
  ] as const
  const total = overview && (new Intl.PluralRules(locale).select(overview.totalProblems) === 'one' ? copy.ledgerTotalOne : copy.ledgerTotalOther)
    .replace('{count}', number.format(overview.totalProblems))

  return <section className="home-ledger" aria-labelledby="ledger-heading" aria-busy={!overview}>
    <div className="home-ledger-caption">
      <h2 id="ledger-heading"><span className="home-live-dot" aria-hidden="true" />{copy.ledgerTitle}</h2>
      <p>{total ?? copy.ledgerLoading}</p>
    </div>
    <ul className="home-ledger-stats">
      {stats.map(stat => <li key={stat.key}>
        <a href={stat.href}>
          <span className="home-stat-value">{overview ? number.format(overview[stat.key]) : '—'}</span>
          <span className="home-stat-label">{stat.icon}{stat.label}</span>
        </a>
      </li>)}
    </ul>
  </section>
}

function DiscoveryJourney({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'home')
  const number = new Intl.NumberFormat(locale, { minimumIntegerDigits: 2 })
  const steps = [
    { icon: Pickaxe, title: copy.stepStake, text: copy.stepStakeText },
    { icon: ScanLine, title: copy.stepAssay, text: copy.stepAssayText },
    { icon: Award, title: copy.stepInscribe, text: copy.stepInscribeText },
  ]
  return <section className="home-journey" aria-labelledby="journey-heading">
    <h2 id="journey-heading" className="engraved-label">{copy.journeyTitle}</h2>
    <ol className="home-steps">
      {steps.map(({ icon: Icon, title, text }, index) => <li className="home-step" key={index}>
        <span className="home-step-number" aria-hidden="true">{number.format(index + 1)}</span>
        <Icon className="home-step-icon" size={20} strokeWidth={1.75} aria-hidden="true" />
        <h3>{title}</h3>
        <p>{text}</p>
      </li>)}
    </ol>
  </section>
}

export function HomePage({ locale, account }: { locale: Locale; account: BrowserAccount }) {
  const copy = messages(locale, 'home')
  const proved = useVerifiedExample(locale, 'proved')
  const disproved = useVerifiedExample(locale, 'disproved')
  const examples = <VerifiedExamples key={locale} locale={locale} proved={proved} disproved={disproved} />
  const number = new Intl.NumberFormat(locale)
  const subject = account.session?.user?.subject ?? null
  const [revision, setRevision] = useState(0)
  const [loadedFeed, setFeed] = useState<(FeedRequest & Awaited<ReturnType<typeof readHotProblems>>) | null>(null)
  const [failed, setFailed] = useState<FeedRequest | null>(null)
  const [submitting, setSubmitting] = useState<string | null>(null)
  const [notice, setNotice] = useState<{ subject: string; message: string } | null>(null)
  const voteRequest = useRef<AbortController | null>(null)
  const feed = loadedFeed?.locale === locale ? loadedFeed : null
  const currentFeed = feed?.subject === subject && feed.revision === revision
  const loadFailed = failed?.locale === locale && failed.subject === subject && failed.revision === revision
  const refreshing = !currentFeed && !loadFailed
  const requiresSignIn = currentFeed && feed.requiresSignIn

  useEffect(() => {
    const request = new AbortController()
    void readHotProblems(locale, subject, request.signal).then(
      result => { if (!request.signal.aborted) setFeed({ locale, subject, revision, ...result }) },
      () => { if (!request.signal.aborted) setFailed({ locale, subject, revision }) },
    )
    return () => request.abort()
  }, [locale, subject, revision])

  useEffect(() => {
    setSubmitting(null)
    setNotice(null)
    return () => {
      voteRequest.current?.abort()
      voteRequest.current = null
    }
  }, [subject])

  const hasOpenProblems = Boolean(feed?.problems.length)

  function reload() {
    setRevision(value => value + 1)
  }

  async function vote(problem: HotProblem) {
    if (!subject || !currentFeed || requiresSignIn || problem.voted || voteRequest.current) return
    const request = new AbortController()
    voteRequest.current = request
    setSubmitting(problem.problemId)
    setNotice(null)
    try {
      await voteForProblem(problem.problemId, subject, request.signal)
      if (request.signal.aborted) return
      setNotice({ subject, message: 'voteSaved' })
      reload()
    } catch (error) {
      if (request.signal.aborted) return
      if (error instanceof ProblemVoteError && (error.status === 401 || error.code === 'account_changed')) {
        void account.refresh()
      } else if (error instanceof ProblemVoteError && (error.status === 404 || error.code === 'problem_resolved')) {
        setNotice({ subject, message: 'problemUnavailable' })
      } else {
        setNotice({ subject, message: 'voteError' })
      }
      reload()
    } finally {
      if (voteRequest.current === request) {
        voteRequest.current = null
        setSubmitting(null)
      }
    }
  }

  return <main className="shell home-page">
    <header className="home-hero">
      <div className="home-introduction">
        <p className="home-eyebrow engraved-label">{copy.eyebrow}</p>
        <h1>{copy.headline}</h1>
        <p className="home-summary">{copy.intro}</p>
        <div className="home-actions">
          <a className="primary-button home-catalog" href={statusHref(locale, 'unproved')}>
            {copy.catalog}<ArrowRight size={16} aria-hidden="true" />
          </a>
          <a className="secondary-button home-story" href={pageHref(locale, 'story')}>
            <ScrollText size={16} aria-hidden="true" />{copy.storyLink}
          </a>
        </div>
      </div>
      <HeroInscriptionPlate locale={locale} specimen={heroSpecimen([proved.example, disproved.example])} />
    </header>
    <LedgerTelemetry locale={locale} />
    <DiscoveryJourney locale={locale} />
    <div className="home-directory">
      {!hasOpenProblems && examples}
      <section key="ranking" className="home-ranking" aria-labelledby="hot-heading">
        <header className="home-section-heading">
          <div>
            <div className="home-section-title"><TrendingUp size={18} aria-hidden="true" /><h2 id="hot-heading">{copy.title}</h2></div>
            <p>{copy.ranking}</p>
          </div>
          {account.session?.enabled && !subject && Boolean(feed?.problems.length) && <a className="home-sign-in" href={pageHref(locale, 'account')}>{copy.signIn}</a>}
        </header>
        {requiresSignIn && <p className="home-session">
          <a href={pageHref(locale, 'account')}>{copy.voteSignIn}</a>
        </p>}
        {account.error && <p className="home-session">
          {copy.sessionError} <button type="button" className="home-retry" onClick={account.refresh}>{copy.retry}</button>
        </p>}
        {notice && notice.subject === subject && <p className="home-feedback" role="status">{copy[notice.message]}</p>}
        {refreshing && !feed?.problems.length && <p className="home-message" role="status">{copy.loading}</p>}
        {loadFailed && <div className="home-message" role="alert">
          <span>{copy.loadError}</span> <button type="button" className="home-retry" onClick={() => {
            void account.refresh()
            reload()
          }}>{copy.retry}</button>
        </div>}
        {currentFeed && feed.problems.length === 0 && <div className="home-message home-empty">
          <span className="home-empty-icon"><BookOpen size={22} strokeWidth={1.5} aria-hidden="true" /></span>
          <div><h3>{copy.empty}</h3><p>{copy.emptyHint}</p></div>
        </div>}
        {feed && feed.problems.length > 0 && <ol className="home-problems" aria-busy={refreshing}>
          {feed.problems.map((problem, index) => {
            const voted = subject !== null && currentFeed && problem.voted
            const pending = submitting === problem.problemId
            return <li key={problem.problemId} className="home-problem">
              <span className="home-rank" aria-hidden="true">{number.format(index + 1)}</span>
              <div className="home-problem-details">
                <a className="home-problem-title" href={problemHref(locale, problem.problemId)}>{problem.title}</a>
                <OriginByline locale={locale} origin={problem.literature?.origin} articleHref={problemHref(locale, problem.problemId)} />
                <ProblemTags locale={locale} tags={problem.tags} literature={problem.literature} />
                <p className="home-problem-meta">
                  <span className="home-problem-id">{problem.problemId}</span>
                </p>
              </div>
              <div className="home-vote">
                <VoteCount count={problem.voteCount} locale={locale} />
                {subject && !requiresSignIn && <VoteButton locale={locale} title={problem.title}
                  voted={voted} pending={pending} disabled={!currentFeed || submitting !== null || account.leaving}
                  onVote={() => void vote(problem)} />}
              </div>
            </li>
          })}
        </ol>}
      </section>
      {hasOpenProblems && examples}
    </div>
  </main>
}
