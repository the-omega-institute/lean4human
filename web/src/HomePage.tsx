import { useEffect, useRef, useState } from 'react'
import { ArrowRight, ArrowUp, BookOpen, Check, Circle, CircleCheck, CircleSlash, TrendingUp } from 'lucide-react'
import { pageHref } from './locale'
import type { Locale } from './locale'
import { ProblemContext } from './ProblemContext'
import { messages } from './messages'
import { catalogHref, problemHref, readVerifiedExample, tagName } from './problems'
import { ProblemVoteError, readHotProblems, voteForProblem } from './hotProblems'
import type { HotProblem } from './hotProblems'
import type { BrowserAccount } from './useBrowserAccount'
import trefoil from './assets/trefoil.webp'
import './home.css'

const proofCollections = [
  { status: 'unproved', Icon: Circle },
  { status: 'proved', Icon: CircleCheck },
  { status: 'disproved', Icon: CircleSlash },
] as const

type FeedRequest = { locale: Locale; subject: string | null; revision: number }

function VerifiedExample({ locale, status }: { locale: Locale; status: 'proved' | 'disproved' }) {
  const copy = messages(locale, 'home')
  const statusText = messages(locale, 'problems')[status]
  const [attempt, setAttempt] = useState(0)
  const [result, setResult] = useState<Awaited<ReturnType<typeof readVerifiedExample>> | 'error'>()
  useEffect(() => {
    const request = new AbortController()
    void readVerifiedExample(locale, status, request.signal).then(
      example => { if (!request.signal.aborted) setResult(example) },
      () => { if (!request.signal.aborted) setResult('error') },
    )
    return () => request.abort()
  }, [locale, status, attempt])

  if (result === null) return null
  if (result === undefined) return <li role="status">{copy.loadingExample.replace('{status}', statusText)}</li>
  if (result === 'error') return <li role="alert">
    {copy.exampleError.replace('{status}', statusText)}{' '}
    <button type="button" className="home-retry" onClick={() => {
      setResult(undefined)
      setAttempt(value => value + 1)
    }}>{copy.retry}</button>
  </li>

  return <li>
    <span className="home-result-status">{statusText}</span>
    <a className="home-problem-title" href={problemHref(locale, result.problemId)}>{result.title}</a>
    <ProblemContext literature={result.literature} locale={locale} status={result.status} />
    {result.tags.length > 0 && <p className="home-subjects">{result.tags.map(tag => tagName(tag, locale)).join(' · ')}</p>}
  </li>
}

function VerifiedExamples({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'home')
  const problemCopy = messages(locale, 'problems')
  return <section className="home-examples" aria-labelledby="examples-heading">
    <div className="home-section-title"><BookOpen size={18} aria-hidden="true" /><h2 id="examples-heading">{copy.examples}</h2></div>
    <ul className="home-example-list">
      <VerifiedExample locale={locale} status="proved" />
      <VerifiedExample locale={locale} status="disproved" />
    </ul>
    <p className="home-no-examples">{copy.noExamples}</p>
    <nav className="home-collections" aria-label={copy.browseStatus}>
      {proofCollections.map(({ status, Icon }) => <a key={status} href={catalogHref(locale, { status, q: '', subjects: [], tags: [] })}>
        <Icon size={14} aria-hidden="true" />{problemCopy[status]}
      </a>)}
    </nav>
  </section>
}

export function HomePage({ locale, account }: { locale: Locale; account: BrowserAccount }) {
  const copy = messages(locale, 'home')
  const examples = <VerifiedExamples key={locale} locale={locale} />
  const number = new Intl.NumberFormat(locale)
  const plural = new Intl.PluralRules(locale)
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
        <h1>{copy.headline}</h1>
        <p className="home-summary">{copy.intro}</p>
        <a className="primary-button home-catalog" href={catalogHref(locale, { status: 'all', q: '', subjects: [], tags: [] })}>
          {copy.catalog}<ArrowRight size={16} aria-hidden="true" />
        </a>
      </div>
      <figure className="home-plate">
        <div className="home-graph">
          <img src={trefoil} alt="" width="943" height="760" fetchPriority="high" />
        </div>
        <figcaption><span>{copy.knot}</span><span>3₁</span></figcaption>
      </figure>
    </header>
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
            const count = copy[plural.select(problem.voteCount) === 'one' ? 'voteCountOne' : 'voteCountOther']
              .replace('{count}', number.format(problem.voteCount))
            return <li key={problem.problemId} className="home-problem">
              <span className="home-rank" aria-hidden="true">{number.format(index + 1)}</span>
              <div className="home-problem-details">
                <a className="home-problem-title" href={problemHref(locale, problem.problemId)}>{problem.title}</a>
                <ProblemContext literature={problem.literature} locale={locale} status="unproved" />
                <p className="home-problem-meta">
                  <span className="home-problem-id">{problem.problemId}</span>
                  {problem.tags.length > 0 && <span className="home-subjects">{problem.tags.map(tag => tagName(tag, locale)).join(' · ')}</span>}
                </p>
              </div>
              <div className="home-vote">
                <span className="home-vote-count">{count}</span>
                {subject && !requiresSignIn && <button type="button" className="secondary-button" aria-disabled={!currentFeed || voted || submitting !== null}
                  aria-label={(pending ? copy.voting : voted ? copy.votedFor : copy.voteFor).replace('{title}', () => problem.title)}
                  aria-pressed={voted} onClick={() => void vote(problem)}>
                  {voted ? <Check size={15} aria-hidden="true" /> : <ArrowUp size={15} aria-hidden="true" />}
                  {pending ? copy.pending : voted ? copy.voted : copy.vote}
                </button>}
              </div>
            </li>
          })}
        </ol>}
      </section>
      {hasOpenProblems && examples}
    </div>
  </main>
}
