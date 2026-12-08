import { Check, Circle, CircleCheck, CircleDot, CirclePause, GitBranch } from 'lucide-react'
import type { ReactNode } from 'react'
import { paperProgress, paperStages } from './papers'
import './papers.css'

type Copy = Record<string, string>
const toneIcons = { active: CircleDot, attention: GitBranch, success: CircleCheck, neutral: Circle }

export function PaperStatus({ status, copy }: { status: string; copy: Copy }) {
  const progress = paperProgress(status)
  const Icon = progress.status === 'blocked' ? CirclePause : toneIcons[progress.tone]
  return <span className="paper-status" data-tone={progress.tone}>
    <Icon size={16} aria-hidden="true" />{copy[progress.status]}
  </span>
}

export function PaperProgress({ status, copy, children, versioned }: { status: string; copy: Copy; children: ReactNode; versioned?: boolean }) {
  const progress = paperProgress(status)
  const current = progress.stage === null ? -1 : paperStages.indexOf(progress.stage)
  return <section className="paper-progress" aria-labelledby="paper-progress-heading">
    <div className="paper-progress-heading">
      <h2 id="paper-progress-heading">{copy.roundProgress}</h2>
      <PaperStatus status={status} copy={copy} />
    </div>
    <ol className="paper-steps" aria-label={copy.roundStages} role="list">
      {paperStages.map((stage, index) => {
        const selected = stage === progress.stage
        const done = index < current
        return <li key={stage} aria-current={selected ? 'step' : undefined} data-done={done || undefined}>
          <span className="paper-step-mark" aria-hidden="true">{done ? <Check size={14} /> : index + 1}</span>
          <span className="paper-step-label">{copy['phase-' + stage]}
            {selected && <small>{copy.currentStage}</small>}
            {done && <span className="visually-hidden"> · {copy.stagePassed}</span>}
          </span>
        </li>
      })}
    </ol>
    <div className="paper-progress-note">
      <p>{(versioned && copy['versioned-' + progress.status]) || copy['next-' + progress.status]}</p>
      {children}
    </div>
    <details className="paper-branches">
      <summary>{copy.showTransitions}</summary>
      <dl>
        <dt>{copy.branchReview}</dt><dd>{versioned ? copy.versionedReviewRule : copy.branchReviewRule}</dd>
        <dt>{copy.branchExecution}</dt><dd>{versioned ? copy.versionedExecutionRule : copy.branchExecutionRule}</dd>
        <dt>{copy.branchEnd}</dt><dd>{copy.branchEndRule}</dd>
      </dl>
    </details>
  </section>
}
