import { useEffect, useRef, useState } from 'react'
import { Check, Copy } from 'lucide-react'
import { buildGoalPrompt, type PaperChoice, type SkillTask, type TopicTask } from './agentPrompt'
import { readPaperPreferences } from './account'
import type { BrowserAccount } from './useBrowserAccount'
import { pageHref, type Locale } from './locale'
import { messages } from './messages'
import { contributionTermsHref } from './paperRoutes'
import './agentQuickstart.css'

// Read once per confirmed account, even when switching research directions.
export function TopicInvocation({ locale, label, account, task }: {
  locale: Locale; label: string; account: BrowserAccount; task: (choice?: PaperChoice) => TopicTask
}) {
  const copy = messages(locale, 'home')
  const problem = messages(locale, 'problems')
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
  if (pending) return <p role="status">{copy.agentLoading}</p>
  const failed = !!account.error || (!!subject && !sample?.choice)
  const prompt = task(failed ? { mode: 'lean' } : subject ? sample?.choice : undefined)
  const writeup = prompt.skill === 'lean4human-pr-paper'
  return <>
    {failed && <p role="alert" className="agent-settings-warning">{copy.agentFailed}{' '}
      <button type="button" onClick={account.refresh}>{copy.retry}</button>
    </p>}
    <SkillInvocation locale={locale} label={writeup ? problem.writeOnly : label} prompt={prompt}
      skillLabel={prompt.skill === 'lean4human-auto' ? copy.agentAutoGuide : writeup ? problem.paperGuide : copy.agentGuide} />
    <div className="agent-terms">
      <span>{copy.agentTaskTerms} <a href={contributionTermsHref(locale)}>{problem.contributionTerms}</a></span>
      <a href={pageHref(locale, 'account') + '#paper-preferences'}>{copy.agentPreferences}</a>
    </div>
  </>
}

export function SkillInvocation({ locale, prompt: task, label, skillLabel }: {
  locale: Locale; prompt: SkillTask; label: string; skillLabel?: string
}) {
  const copy = messages(locale, 'home')
  const { text: prompt, source, cmaHref } = buildGoalPrompt(task, copy)
  const field = useRef<HTMLElement>(null)
  const disclosure = useRef<HTMLDetailsElement>(null)
  const compact = 'site' in task
  const byline = 'paper' in task && task.paper?.mode !== 'lean' && (task.paper?.authorName || task.paper?.orcid)
  const [feedback, setFeedback] = useState<{ prompt: string; result: 'copied' | 'selected' }>()
  const result = feedback?.prompt === prompt ? feedback.result : undefined

  async function copyPrompt() {
    const element = field.current
    try {
      await navigator.clipboard.writeText(prompt)
      setFeedback({ prompt, result: 'copied' })
    } catch {
      if (!element || element.textContent !== prompt) return
      if (disclosure.current) disclosure.current.open = true
      element.focus()
      const range = document.createRange()
      range.selectNodeContents(element)
      const selection = window.getSelection()
      selection?.removeAllRanges()
      selection?.addRange(range)
      setFeedback({ prompt, result: 'selected' })
    }
  }

  const command = <pre aria-label={label}><code ref={field} tabIndex={0}>{prompt}</code></pre>
  return <div className="skill-invocation">
    {!compact && command}
    <div className="skill-invocation-actions">
      <button type="button" className="primary-button" aria-label={copy.agentCopy + ' · ' + label} onClick={() => void copyPrompt()}>
        {result === 'copied' ? <Check size={16} aria-hidden="true" /> : <Copy size={16} aria-hidden="true" />}{copy.agentCopy}
      </button>
      {cmaHref && <a className="secondary-button" href={cmaHref} rel="noreferrer">
        <img src="/cma-pixel.svg" width="20" height="20" alt="" />
        {copy.agentCma}
      </a>}
      <a href={source}>{skillLabel ?? copy.agentInstall}</a>
      <span role="status">{result === 'copied' ? copy.agentCopied : result === 'selected' ? copy.agentSelected : ''}</span>
    </div>
    {compact && <details ref={disclosure} className="agent-command">
      <summary>{byline ? copy.agentShowByline : copy.agentShowCommand}</summary>
      {command}
    </details>}
  </div>
}
