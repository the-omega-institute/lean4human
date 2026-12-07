import {
  ArrowUpRight, Award, BadgeCheck, Diamond, FileCode2, GitCommitHorizontal, GitPullRequest, Pickaxe, PlayCircle, ScanLine,
} from 'lucide-react'
import type { ReactNode } from 'react'
import { inscriptionDisplay } from './browserPolicy.ts'
import type { Locale } from './locale'
import { messages } from './messages'
import { OriginByline, ProblemContext, TagIcon } from './ProblemContext'
import { inscriptionDate, problemHref, shortSha } from './problems'
import type { ProblemSummary, ProofInscription, ProofStatus } from './problems'
import './inscription.css'

// The permanent identifier without its title slug, e.g. L4H-20261202-120102-ABCD.
function stampOf(problemId: string) {
  return problemId.split('-').slice(0, 4).join('-')
}

// Places an element where a message has its {key} placeholder.
function fill(template: string, key: string, value: ReactNode) {
  const [before, after = ''] = template.split('{' + key + '}')
  return <>{before}{value}{after}</>
}

function VerifiedDate({ inscription, template }: { inscription: ProofInscription; template: string }) {
  return <span className="inscription-date">
    {fill(template, 'date', <time dateTime={inscription.verifiedAt}>{inscriptionDate(inscription)}</time>)}
  </span>
}

function Login({ login }: { login: string }) {
  return <bdi translate="no">@{login}</bdi>
}

export function InlineInscriptionBadge({ locale, status, inscription }: {
  locale: Locale; status: ProofStatus; inscription?: ProofInscription
}) {
  const display = inscriptionDisplay(status !== 'unproved', Boolean(inscription), Boolean(inscription?.author))
  if (display === 'hidden' || !inscription) return null
  const copy = messages(locale, 'problems')
  if (display === 'commit') {
    return <span className="inscription-badge" data-display={display}>
      <BadgeCheck size={14} aria-hidden="true" />
      <span>{fill(copy.verifiedBadge, 'sha', <code>{shortSha(inscription.proofSha)}</code>)}</span>
    </span>
  }
  return <span className="inscription-badge" data-display={display}>
    <Award size={14} aria-hidden="true" />
    <span>{fill(copy.inscribedBadge, 'login', <span className="inscription-badge-name"><Login login={inscription.author!.login} /></span>)}</span>
    <time className="inscription-badge-date" dateTime={inscription.verifiedAt}>{inscriptionDate(inscription)}</time>
  </span>
}

function Blueprint({ locale, state }: { locale: Locale; state: 'loading' | 'empty' | 'error' }) {
  const copy = messages(locale, 'problems')
  const steps = [
    { icon: FileCode2, title: 'Target.lean', note: copy.blueprintTargetNote },
    { icon: ScanLine, title: copy.blueprintAssay, note: copy.blueprintAssayNote },
    { icon: Award, title: copy.blueprintInscription, note: copy.blueprintInscriptionNote },
  ]
  const caption = state === 'loading' ? copy.blueprintLoading : state === 'error' ? copy.blueprintError : copy.blueprintEmpty
  return <figure className="inscription-plate inscription-blueprint" aria-busy={state === 'loading'}>
    <div className="plate-bar">
      <span className="plate-eyebrow"><Diamond size={12} aria-hidden="true" />{copy.assayBlueprint}</span>
    </div>
    <ol className="blueprint-flow">
      {steps.map(({ icon: Icon, title, note }, index) => <li key={index}>
        <span className="blueprint-node"><Icon size={17} strokeWidth={1.75} aria-hidden="true" /></span>
        <span className="blueprint-text">
          <strong translate={index === 0 ? 'no' : undefined}>{title}</strong>
          <span>{note}</span>
        </span>
      </li>)}
    </ol>
    <figcaption role="status">{caption}</figcaption>
  </figure>
}

// The hero specimen: the latest inscribed discovery, or the assay blueprint
// while loading and whenever no inscription can be shown.
export function HeroInscriptionPlate({ locale, specimen }: {
  locale: Locale; specimen: ProblemSummary | null | undefined | 'error'
}) {
  if (specimen === undefined) return <Blueprint locale={locale} state="loading" />
  if (specimen === 'error') return <Blueprint locale={locale} state="error" />
  if (!specimen || inscriptionDisplay(specimen.status !== 'unproved', Boolean(specimen.inscription), Boolean(specimen.inscription?.author)) === 'hidden') {
    return <Blueprint locale={locale} state="empty" />
  }
  return <InscriptionPlate locale={locale} problem={specimen} />
}

// An archival plaque for one settled proposition; nothing when it has no inscription.
export function InscriptionPlate({ locale, problem: specimen }: { locale: Locale; problem: ProblemSummary }) {
  const inscription = specimen.inscription
  if (!inscription || inscriptionDisplay(specimen.status !== 'unproved', true, Boolean(inscription.author)) === 'hidden') return null
  const copy = messages(locale, 'problems')
  const verdict = inscription.verdict
  return <figure className="inscription-plate" data-verdict={verdict}>
    <div className="plate-bar">
      <span className="plate-eyebrow"><Diamond size={12} aria-hidden="true" />{copy.inscribedDiscovery}</span>
      <span className="plate-verdict"><TagIcon category="status" tagKey={verdict} />{copy[verdict === 'proved' ? 'verdictProved' : 'verdictDisproved']}</span>
    </div>
    <div className="plate-body">
      <span className="plate-id" title={specimen.problemId} translate="no">{stampOf(specimen.problemId)}</span>
      <a className="plate-title" href={problemHref(locale, specimen.problemId)}>{specimen.title}</a>
      <OriginByline locale={locale} origin={specimen.literature?.origin} articleHref={problemHref(locale, specimen.problemId)} />
      <ProblemContext literature={specimen.literature} locale={locale} status={specimen.status} />
    </div>
    <div className="plate-nameplate">
      <span className="plate-role">{copy[verdict === 'proved' ? 'firstProver' : 'firstDisprover']}</span>
      {inscription.author
        ? <strong className="plate-name"><Login login={inscription.author.login} /></strong>
        : <strong className="plate-name plate-name-pending">{copy.attributionPending}</strong>}
      {!inscription.author && <span className="plate-note">{copy.attributionPendingNote}</span>}
      <VerifiedDate inscription={inscription} template={copy.verifiedOn} />
    </div>
    <figcaption className="plate-evidence">
      <a href={inscription.commitUrl} title={inscription.proofSha}>
        <GitCommitHorizontal size={14} aria-hidden="true" />
        <span className="visually-hidden">{copy.inscriptionCommit} </span><code>{shortSha(inscription.proofSha)}</code>
      </a>
      {inscription.pullRequestUrl && inscription.pullRequestNumber && <a href={inscription.pullRequestUrl}>
        <GitPullRequest size={14} aria-hidden="true" />{copy.inscriptionPr.replace('{number}', inscription.pullRequestNumber)}
      </a>}
    </figcaption>
  </figure>
}

// The first verified solution of a settled proposition, shown in the detail header.
export function DetailInscriptionPlaque({ locale, status, inscription, sourcesHref }: {
  locale: Locale; status: ProofStatus; inscription?: ProofInscription; sourcesHref?: string
}) {
  const display = inscriptionDisplay(status !== 'unproved', Boolean(inscription), Boolean(inscription?.author))
  if (display === 'hidden' || !inscription) return null
  const copy = messages(locale, 'problems')
  const verdict = inscription.verdict
  const run = inscription.runAttempt && inscription.runAttempt > 0
    ? copy.inscriptionRunAttempt.replace('{number}', String(inscription.runAttempt)) : copy.inscriptionRun
  return <section className="inscription-plaque" data-verdict={verdict} aria-labelledby="inscription-heading">
    <h2 id="inscription-heading" className="plaque-role">
      <Award size={16} aria-hidden="true" />{copy[verdict === 'proved' ? 'firstProver' : 'firstDisprover']}
    </h2>
    {inscription.author ? <p className="plaque-name"><Login login={inscription.author.login} /></p>
      : <p className="plaque-name plaque-name-pending">{copy.attributionPending}</p>}
    <p className="plaque-meta">
      <VerifiedDate inscription={inscription} template={copy.verifiedOn} />
      {inscription.author
        ? <span translate="no">{copy.githubIdLabel.replace('{id}', inscription.author.githubId)}</span>
        : <span>{copy.attributionPendingNote}</span>}
    </p>
    <ul className="plaque-links">
      {inscription.pullRequestUrl && inscription.pullRequestNumber && <li><a href={inscription.pullRequestUrl}>
        <GitPullRequest size={15} aria-hidden="true" />{copy.inscriptionPr.replace('{number}', inscription.pullRequestNumber)}<ArrowUpRight size={13} aria-hidden="true" />
      </a></li>}
      <li><a href={inscription.commitUrl} title={inscription.proofSha}>
        <GitCommitHorizontal size={15} aria-hidden="true" />{copy.inscriptionCommit} <code>{shortSha(inscription.proofSha)}</code><ArrowUpRight size={13} aria-hidden="true" />
      </a></li>
      {inscription.runUrl && <li><a href={inscription.runUrl}>
        <PlayCircle size={15} aria-hidden="true" />{run}<ArrowUpRight size={13} aria-hidden="true" />
      </a></li>}
    </ul>
    <p className="plaque-note">
      {copy.inscriptionHonesty}{sourcesHref && <> <a href={sourcesHref}>{copy.inscriptionSources}</a></>}
    </p>
  </section>
}

export function UnclaimedVeinBanner({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'problems')
  return <section className="vein-banner" aria-labelledby="vein-heading">
    <h2 id="vein-heading"><Pickaxe size={16} aria-hidden="true" />{copy.unclaimedVein}</h2>
    <p>{copy.unclaimedVeinNote}</p>
    <span className="vein-slot" aria-hidden="true">@</span>
  </section>
}
