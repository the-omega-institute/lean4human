import { useEffect, useState } from 'react'
import {
  ArrowRight, Award, Ban, Fingerprint, FileCode2, GitPullRequest, Link2, Pickaxe, ScanLine, Scale,
} from 'lucide-react'
import { InscriptionPlate } from './DiscoveryInscription'
import { LedgerTelemetry } from './HomePage'
import { MathObservatory3D } from './MathObservatory3D'
import { pageHref } from './locale'
import type { Locale } from './locale'
import { messages } from './messages'
import { ProblemContext, TagIcon } from './ProblemContext'
import { allProblems, browseProblems, catalogHref, problemHref } from './problems'
import type { ProblemSummary } from './problems'
import './story.css'

const settledFilters = { ...allProblems, tags: [{ category: 'status' as const, key: 'proved' }, { category: 'status' as const, key: 'disproved' }] }
const shownPlates = 6

function newestFirst(left: ProblemSummary, right: ProblemSummary) {
  const time = (problem: ProblemSummary) => problem.inscription ? Date.parse(problem.inscription.verifiedAt) : 0
  return time(right) - time(left)
}

function LiveLedger({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'story')
  const problemCopy = messages(locale, 'problems')
  const [attempt, setAttempt] = useState(0)
  const [loaded, setLoaded] = useState<{ locale: Locale; attempt: number; problems: ProblemSummary[] | 'error' }>()
  useEffect(() => {
    const request = new AbortController()
    void browseProblems(locale, settledFilters, request.signal).then(
      page => { if (!request.signal.aborted) setLoaded({ locale, attempt, problems: page.problems }) },
      () => { if (!request.signal.aborted) setLoaded({ locale, attempt, problems: 'error' }) },
    )
    return () => request.abort()
  }, [locale, attempt])
  const problems = loaded?.locale === locale && loaded.attempt === attempt ? loaded.problems : undefined

  let body
  if (problems === undefined) body = <p className="story-ledger-message" role="status">{copy.liveLoading}</p>
  else if (problems === 'error') body = <p className="story-ledger-message" role="alert">
    {copy.liveError} <button type="button" className="home-retry" onClick={() => setAttempt(value => value + 1)}>{copy.retry}</button>
  </p>
  else if (problems.length === 0) body = <p className="story-ledger-message">{copy.liveEmpty}</p>
  else {
    const inscribed = problems.filter(problem => problem.inscription).sort(newestFirst).slice(0, shownPlates)
    const receiptsPending = problems.filter(problem => !problem.inscription).slice(0, shownPlates)
    body = <>
      {inscribed.length > 0 && <ul className="story-plates">
        {inscribed.map(problem => <li key={problem.problemId}><InscriptionPlate locale={locale} problem={problem} /></li>)}
      </ul>}
      {receiptsPending.length > 0 && <ul className="story-settled">
        {receiptsPending.map(problem => <li key={problem.problemId}>
          <span className="story-settled-verdict"><TagIcon category="status" tagKey={problem.status} />
            {problemCopy[problem.status === 'proved' ? 'verdictProved' : 'verdictDisproved']}</span>
          <a href={problemHref(locale, problem.problemId)}>{problem.title}</a>
          <ProblemContext literature={problem.literature} locale={locale} status={problem.status} />
        </li>)}
      </ul>}
    </>
  }

  return <section className="story-section story-ledger" aria-labelledby="ledger-proof-heading">
    <header className="story-section-heading">
      <p className="engraved-label">{copy.liveEyebrow}</p>
      <h2 id="ledger-proof-heading">{copy.liveTitle}</h2>
      <p>{copy.liveIntro}</p>
    </header>
    <LedgerTelemetry locale={locale} />
    {body}
    <a className="catalog-text-link story-ledger-all" href={catalogHref(locale, settledFilters)}>
      {copy.liveAll}<ArrowRight size={15} aria-hidden="true" />
    </a>
  </section>
}

export function StoryPage({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'story')
  const tenets = [
    { name: copy.tenetVein, text: copy.tenetVeinText },
    { name: copy.tenetAssay, text: copy.tenetAssayText },
    { name: copy.tenetName, text: copy.tenetNameText },
  ]
  const holds = [
    { icon: Pickaxe, title: copy.holdsVein, text: copy.holdsVeinText },
    { icon: ScanLine, title: copy.holdsAssay, text: copy.holdsAssayText },
    { icon: Award, title: copy.holdsName, text: copy.holdsNameText },
  ]
  const stops = [
    { icon: Scale, title: copy.stopsHistory, text: copy.stopsHistoryText },
    { icon: Ban, title: copy.stopsHype, text: copy.stopsHypeText },
  ]
  const chain = [
    { icon: FileCode2, title: copy.chainTarget, text: copy.chainTargetText },
    { icon: GitPullRequest, title: copy.chainPr, text: copy.chainPrText },
    { icon: ScanLine, title: copy.chainAssay, text: copy.chainAssayText },
    { icon: Fingerprint, title: copy.chainInscription, text: copy.chainInscriptionText },
  ]
  const ordinal = new Intl.NumberFormat(locale, { minimumIntegerDigits: 2 })

  return <main className="shell story-page">
    <header className="story-hero">
      <div className="story-hero-text">
        <p className="engraved-label story-eyebrow">{copy.eyebrow}</p>
        <h1 id="story-heading" tabIndex={-1}>{copy.manifestoTitle}</h1>
        <p className="story-lead">{copy.manifestoLead}</p>
      </div>
      <div className="story-monument"><MathObservatory3D locale={locale} defaultSpecimen="klein" variant="monument" /></div>
    </header>

    <section className="story-section story-manifesto" aria-labelledby="manifesto-heading">
      <h2 id="manifesto-heading" className="story-belief">{copy.manifestoBelief}</h2>
      <ol className="story-tenets">
        {tenets.map(({ name, text }, index) => <li key={index}>
          <span className="story-tenet-number" aria-hidden="true">{ordinal.format(index + 1)}</span>
          <p><strong>{name}</strong><span>{text}</span></p>
        </li>)}
      </ol>
      <p className="story-signoff">{copy.manifestoClose}</p>
    </section>

    <section className="story-section" aria-labelledby="metaphor-heading">
      <header className="story-section-heading">
        <p className="engraved-label">{copy.metaphorEyebrow}</p>
        <h2 id="metaphor-heading">{copy.metaphorTitle}</h2>
      </header>
      <div className="story-metaphor">
        <div className="story-ledger-column" data-kind="holds">
          <h3>{copy.holdsTitle}</h3>
          <ul>{holds.map(({ icon: Icon, title, text }) => <li key={title}>
            <Icon size={18} strokeWidth={1.75} aria-hidden="true" />
            <div><h4>{title}</h4><p>{text}</p></div>
          </li>)}</ul>
        </div>
        <div className="story-ledger-column" data-kind="stops">
          <h3>{copy.stopsTitle}</h3>
          <ul>{stops.map(({ icon: Icon, title, text }) => <li key={title}>
            <Icon size={18} strokeWidth={1.75} aria-hidden="true" />
            <div><h4>{title}</h4><p>{text}</p></div>
          </li>)}</ul>
        </div>
      </div>
    </section>

    <section className="story-section" aria-labelledby="chain-heading">
      <header className="story-section-heading">
        <p className="engraved-label">{copy.chainEyebrow}</p>
        <h2 id="chain-heading">{copy.chainTitle}</h2>
        <p>{copy.chainIntro}</p>
      </header>
      <ol className="story-chain">
        {chain.map(({ icon: Icon, title, text }, index) => <li key={index}>
          <span className="story-chain-node"><Icon size={20} strokeWidth={1.75} aria-hidden="true" /></span>
          <span className="story-chain-number" aria-hidden="true">{ordinal.format(index + 1)}</span>
          <h3>{title}</h3>
          <p>{text}</p>
        </li>)}
      </ol>
    </section>

    <LiveLedger locale={locale} />

    <section className="story-closing" aria-labelledby="closing-heading">
      <h2 id="closing-heading">{copy.closingTitle}</h2>
      <p>{copy.closingText}</p>
      <div className="story-closing-actions">
        <a className="primary-button" href={catalogHref(locale, { ...allProblems, tags: [{ category: 'status', key: 'unproved' }] })}>
          <Pickaxe size={16} aria-hidden="true" />{copy.closingCatalog}<ArrowRight size={16} aria-hidden="true" />
        </a>
        <a className="secondary-button" href={pageHref(locale, 'account')}>
          <Link2 size={16} aria-hidden="true" />{copy.closingAccount}
        </a>
      </div>
    </section>
  </main>
}
