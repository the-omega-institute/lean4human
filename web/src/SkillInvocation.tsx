import { useEffect, useRef, useState } from 'react'
import { Check, Copy } from 'lucide-react'
import { buildGoalPrompt, canonicalSiteOrigin, defaultPaperChoice, type Authorship, type PaperChoice, type ResearchTask, type SkillTask } from './agentPrompt'
import { readPaperPreferences } from './account'
import type { BrowserAccount } from './useBrowserAccount'
import { pageHref, type Locale } from './locale'
import { messages } from './messages'
import { contributionTermsHref } from './paperRoutes'
import './agentQuickstart.css'

type TopicProps = {
  locale: Locale; label: string; scope: string; accepted?: boolean
  task: (choice: PaperChoice) => ResearchTask
}

// The same screen may switch between several one-problem presets. Read once per
// confirmed account, while resetting the local selection for each new task.
export function TopicInvocation({ account, ...props }: TopicProps & { account: BrowserAccount }) {
  const copy = messages(props.locale, 'home')
  const subject = account.confirmedSubject
  const [sample, setSample] = useState<{ subject: string; choice?: PaperChoice }>()
  useEffect(() => {
    if (!subject) {
      setSample(undefined)
      return
    }
    const request = new AbortController()
    void readPaperPreferences(subject, request.signal).then(choice => {
      if (!request.signal.aborted) setSample({ subject, choice })
    }).catch(() => {
      if (!request.signal.aborted) setSample({ subject })
    })
    return () => request.abort()
  }, [subject])
  const pending = account.checkingSession || account.leaving || (!account.session && !account.error) ||
    (!!subject && sample?.subject !== subject)
  const choice = subject ? sample?.choice : account.error ? undefined : defaultPaperChoice
  return <>
    {!pending && !choice && <p role="alert" className="agent-settings-warning">{copy.agentFailed}{' '}
      <button type="button" onClick={account.refresh}>{copy.retry}</button>
    </p>}
    <TopicOptions key={JSON.stringify([props.scope, account.session?.user?.subject, !pending && !choice])} {...props}
      choice={pending ? undefined : choice ?? { mode: 'lean' }} />
  </>
}

function TopicOptions({ locale, label, accepted, task, choice }: TopicProps & { choice?: PaperChoice }) {
  const copy = messages(locale, 'home')
  const problem = messages(locale, 'problems')
  const [paperOverride, setPaper] = useState<boolean>()
  const [doiOverride, setDoi] = useState<boolean>()
  const [authorship, setAuthorship] = useState<Authorship>('joint')
  if (!choice) return <p role="status">{copy.agentLoading}</p>
  const paper = paperOverride ?? choice.mode !== 'lean'
  const doi = doiOverride ?? choice.mode === 'doi'
  const prompt = task({ ...choice, authorship, mode: !paper ? 'lean' : doi ? 'doi' : 'paper' })
  const writeup = prompt.goal === 'writeup'
  return <>
    <label className="agent-paper-option">
      <input type="checkbox" checked={paper} onChange={event => setPaper(event.currentTarget.checked)} />
      <span>{accepted ? problem.writeOnly : copy.agentPaper}
        <small>{accepted ? problem.writeOnlyHint : prompt.goal === 'research' ? copy.agentResearchPaperHint : copy.agentPaperHint}</small>
      </span>
    </label>
    {paper && <label className="agent-paper-option">
      <input type="checkbox" checked={doi} onChange={event => setDoi(event.currentTarget.checked)} />
      <span>{copy.agentDoi}
        <small>{location.origin === canonicalSiteOrigin ? copy.agentDoiHint : copy.agentDoiStage}</small>
      </span>
    </label>}
    {paper && <fieldset className="agent-authorship">
      <legend>{copy.agentAuthorship}</legend>
      {(['joint', 'individual'] as const).map(option =>
        <label key={option}><input type="radio" name="authorship" value={option}
          checked={authorship === option} onChange={() => setAuthorship(option)} />
          {option === 'joint' ? copy.agentJoint : copy.agentIndividual}
        </label>)}
      <p>{authorship === 'joint' ? copy.agentJointHint : copy.agentIndividualHint}</p>
      <p>{copy.agentTaskTerms}{' '}<a href={contributionTermsHref(locale)}>{problem.contributionTerms}</a></p>
    </fieldset>}
    <div className="agent-byline">
      {paper && <span>{copy.agentByline} · <bdi>{choice.authorName || copy.agentNoByline}</bdi>
        {choice.orcid && <> · ORCID <bdi>{choice.orcid}</bdi> ({choice.orcidSource === 'linked' ? copy.agentLinked : copy.agentUnverified})</>}
      </span>}
      <a href={pageHref(locale, 'account') + '#paper-preferences'}>{copy.agentPreferences}</a>
    </div>
    <SkillInvocation locale={locale} label={writeup ? problem.writeOnly : label}
      skillLabel={prompt.paper ? prompt.goal === 'research' ? copy.agentAutoGuide : problem.paperGuide : undefined} prompt={prompt} />
  </>
}

export function SkillInvocation({ locale, prompt: task, label, skillLabel }: {
  locale: Locale; prompt: SkillTask; label: string; skillLabel?: string
}) {
  const copy = messages(locale, 'home')
  const { text: prompt, source, cmaHref } = buildGoalPrompt(task, copy)
  const field = useRef<HTMLElement>(null)
  const [feedback, setFeedback] = useState<{ prompt: string; result: 'copied' | 'selected' }>()
  const result = feedback?.prompt === prompt ? feedback.result : undefined

  async function copyPrompt() {
    const element = field.current
    try {
      await navigator.clipboard.writeText(prompt)
      setFeedback({ prompt, result: 'copied' })
    } catch {
      if (!element || element.textContent !== prompt) return
      element.focus()
      const range = document.createRange()
      range.selectNodeContents(element)
      const selection = window.getSelection()
      selection?.removeAllRanges()
      selection?.addRange(range)
      setFeedback({ prompt, result: 'selected' })
    }
  }

  return <div className="skill-invocation">
    <pre aria-label={label}><code ref={field} tabIndex={0}>{prompt}</code></pre>
    <div className="skill-invocation-actions">
      <button type="button" className="primary-button" aria-label={copy.agentCopy + ' · ' + label} onClick={() => void copyPrompt()}>
        {result === 'copied' ? <Check size={16} aria-hidden="true" /> : <Copy size={16} aria-hidden="true" />}{copy.agentCopy}
      </button>
      {cmaHref && <a className="secondary-button" href={cmaHref} rel="noreferrer">
        <img src="/cma-pixel.svg" width="20" height="20" alt="" />
        {task.skill === 'lean4human-auto' && task.paper ? copy.agentCmaPlain : copy.agentCma}
      </a>}
      <a href={source}>{skillLabel ?? copy.agentInstall}</a>
      <span role="status">{result === 'copied' ? copy.agentCopied : result === 'selected' ? copy.agentSelected : ''}</span>
    </div>
  </div>
}
