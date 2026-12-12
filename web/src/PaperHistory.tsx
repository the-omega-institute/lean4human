import type { ReactNode } from 'react'
import { MathText } from './MathText'
import { paperHistoryDays, paperProgress, type Paper, type FindingResult } from './papers'
import type { Locale } from './locale'
import type en from './messages/en/papers.json'

type Copy = typeof en

export function FindingResults({ findings, copy, points }: {
  findings: FindingResult[]; copy: Record<string, string>; points?: Paper['points']
}) {
  return <ul>{findings.map((finding, index) => {
    const pointIndex = points?.findIndex(point => point.locator === finding.locator) ?? -1
    const label = pointIndex >= 0 ? points?.[pointIndex].locatorLabel ?? finding.locator : finding.locatorLabel ?? finding.locator
    return <li key={index}>
      <strong>{pointIndex < 0 ? label : <a href={'#point-' + (pointIndex + 1)}>{label}</a>}</strong>
      {' · '}{finding.role && <>{copy['findingRole-' + finding.role]} · </>}{copy['findingStatus-' + finding.status]}
      <p>{finding.claim}</p>
      <MathText text={copy.findingEvidence + ' · ' + finding.evidence} />
      {finding.resolutionEvidence && <MathText text={copy.findingResolutionEvidence + ' · ' + finding.resolutionEvidence} />}
    </li>
  })}</ul>
}

export function PublicAlias({ id, copy }: { id: string; copy: Pick<Copy, 'showAlias'> }) {
  if (id.length <= 17) return <code>{id}</code>
  return <details className="paper-alias">
    <summary aria-label={copy.showAlias.replace('{id}', id)}><code>{id.slice(0, 10)}…{id.slice(-6)}</code></summary>
    <code>{id}</code>
  </details>
}

export function ConsensusTally({ paper, copy }: { paper: Paper; copy: Copy }) {
  const review = paper.history?.review
  return <div className="paper-tally">
    {review && <dl aria-label={copy.roundVotes}>
      <div><dt>{copy.supports}</dt><dd>{review.supports}</dd></div>
      <div><dt>{copy.objections}</dt><dd>{review.objections}</dd></div>
    </dl>}
    <div>
      {paper.approvalThreshold !== undefined && <p>{copy.versionThreshold.replace('{count}', String(paper.approvalThreshold))}</p>}
      {!review && <p>{copy.votesUnavailable}</p>}
    </div>
  </div>
}

export function PaperHistory({ paper, copy, locale, corrections }: {
  paper: Paper; copy: Copy; locale: Locale; corrections?: ReactNode
}) {
  const history = paper.history
  const review = history?.review
  const records = history && paperHistoryDays(history)
  const eventLabels: Record<string, string> = {
    submitted: copy['event-submitted'],
    pending: copy['event-pending'],
    adjudicating: copy['event-adjudicating'],
    verified: copy['event-verified'],
  }
  const dateFormat = new Intl.DateTimeFormat(locale, { year: 'numeric', month: 'short', day: 'numeric', timeZone: 'UTC' })
  const timeFormat = new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZone: 'UTC' })
  const reportCount = review && review.supports + review.objections
  const missingStatusDate = history && paper.status !== 'pending'
    && !history.milestones.some(event => event.status === paper.status)

  return <div className="paper-evidence">
    <section id="paper-timeline" tabIndex={-1} aria-labelledby="paper-timeline-heading">
      <header><h2 id="paper-timeline-heading">{copy.timeline}</h2><span>UTC</span></header>
      {records?.days.length ? <ol className="paper-days">{records.days.map(day =>
        <li key={day.date}>
          <time className="paper-day-date" dateTime={day.date}>{dateFormat.format(new Date(day.date))}</time>
          {day.review && <p className="paper-day-review">{copy.reviewDay
            .replace('{supports}', String(day.review.supports))
            .replace('{objections}', String(day.review.objections))}</p>}
          {day.events.map(event => <p className="paper-day-event" key={event.status + event.at}>
            <time dateTime={event.at}>{timeFormat.format(new Date(event.at))}</time>
            <span>{Object.hasOwn(eventLabels, event.status) ? eventLabels[event.status] : copy[paperProgress(event.status).status]}</span>
          </p>)}
        </li>)}</ol> : <p className="paper-record-note">{copy.datesUnavailable}</p>}
      {records && records.undated > 0 && <p className="paper-record-note">{copy.undatedReviews.replace('{count}', String(records.undated))}</p>}
      {missingStatusDate && <p className="paper-record-note">{copy.statusDateUnavailable.replace('{status}', copy[paperProgress(paper.status).status])}</p>}
    </section>
    <section id="paper-participants" tabIndex={-1} aria-labelledby="paper-participants-heading">
      <header><h2 id="paper-participants-heading">{copy.participants}</h2></header>
      <dl className="paper-roles">
        <div><dt>{copy.roundSubmitter}</dt><dd>{paper.contributor
          ? <PublicAlias id={paper.contributor} copy={copy} /> : copy.noPublicAttribution}</dd></div>
        <div><dt>{copy.independentReviewers}</dt><dd>{reportCount == null ? copy.reviewerCountUnavailable
          : reportCount === 0 ? copy.noReviewers : copy.anonymousReviews.replace('{count}', String(reportCount))}</dd></div>
      </dl>
      {corrections}
    </section>
  </div>
}
