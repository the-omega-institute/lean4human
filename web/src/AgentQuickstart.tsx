import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { ArrowRight, Check, ChevronDown, ChevronUp, Copy, Terminal } from 'lucide-react'
import { agentPromptModes, buildAgentParticipationPrompt } from './agentPrompt'
import type { AgentPromptMode } from './agentPrompt'
import { pageHref } from './locale'
import type { Locale } from './locale'
import { messages } from './messages'
import { allProblems, catalogHref } from './problems'
import './agentQuickstart.css'

// Message keys for each prompt mode: [pill label, one-line description].
const modeCopy: Record<AgentPromptMode, readonly [string, string]> = {
  auto: ['agentModeAuto', 'agentModeAutoHint'],
  formalize: ['agentModeFormalize', 'agentModeFormalizeHint'],
  open: ['agentModeOpen', 'agentModeOpenHint'],
}

type Feedback = { locale: Locale; mode: AgentPromptMode; result: 'copied' | 'selected' }

export function AgentQuickstart({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'home')
  const [mode, setMode] = useState<AgentPromptMode>('auto')
  const [expanded, setExpanded] = useState(false)
  const [feedback, setFeedback] = useState<Feedback | null>(null)
  const field = useRef<HTMLTextAreaElement>(null)
  const prompt = buildAgentParticipationPrompt(locale, mode, typeof window === 'undefined' ? undefined : window.location.origin)
  // Feedback belongs to the prompt it copied; switching mode or language clears it.
  const result = feedback?.locale === locale && feedback.mode === mode ? feedback.result : null

  useEffect(() => {
    if (result !== 'copied') return
    const timer = setTimeout(() => setFeedback(null), 4000)
    return () => clearTimeout(timer)
  }, [result, feedback])

  // Expanded: grow the field to the full prompt so the page, not the box, scrolls.
  useLayoutEffect(() => {
    const element = field.current
    if (!element) return
    if (!expanded) {
      element.style.height = ''
      return
    }
    const fit = () => {
      element.style.height = 'auto'
      element.style.height = element.scrollHeight + element.offsetHeight - element.clientHeight + 'px'
    }
    fit()
    window.addEventListener('resize', fit)
    return () => window.removeEventListener('resize', fit)
  }, [expanded, prompt])

  async function copyPrompt() {
    const copied = { locale, mode }
    try {
      await navigator.clipboard.writeText(prompt)
      setFeedback({ ...copied, result: 'copied' })
    } catch {
      field.current?.focus()
      field.current?.select()
      setFeedback({ ...copied, result: 'selected' })
    }
  }

  const [noteBefore, noteAfter = ''] = copy.agentNote.split('{account}')

  return <section className="agent-quickstart" id="agent-quickstart" aria-labelledby="agent-quickstart-heading">
    <header className="agent-quickstart-header">
      <div className="agent-quickstart-intro">
        <p className="agent-quickstart-eyebrow engraved-label"><Terminal size={14} strokeWidth={2} aria-hidden="true" />{copy.agentEyebrow}</p>
        <h2 id="agent-quickstart-heading">{copy.agentTitle}</h2>
        <p className="agent-quickstart-summary">{copy.agentSummary}</p>
      </div>
      <div className="agent-quickstart-action">
        <button type="button" className="primary-button agent-quickstart-copy" data-copied={result === 'copied' || undefined}
          onClick={() => void copyPrompt()}>
          {result === 'copied' ? <Check size={17} aria-hidden="true" /> : <Copy size={17} aria-hidden="true" />}{copy.agentCopy}
        </button>
        <span className="agent-quickstart-status" role="status">
          {result === 'copied' ? copy.agentCopied : result === 'selected' ? copy.agentSelected : ''}
        </span>
      </div>
    </header>
    <div className="agent-quickstart-modes">
      <span id="agent-quickstart-mode-label" className="agent-quickstart-mode-label">{copy.agentModeLabel}</span>
      <div className="agent-quickstart-mode-options" role="group" aria-labelledby="agent-quickstart-mode-label">
        {agentPromptModes.map(option => <button key={option} type="button" className="agent-quickstart-mode"
          aria-pressed={option === mode} aria-describedby={option === mode ? 'agent-quickstart-mode-hint' : undefined}
          onClick={() => setMode(option)}>
          {copy[modeCopy[option][0]]}
        </button>)}
      </div>
      <p id="agent-quickstart-mode-hint" className="agent-quickstart-mode-hint">{copy[modeCopy[mode][1]]}</p>
    </div>
    <div className="agent-quickstart-preview">
      <textarea ref={field} id="agent-quickstart-prompt" className="agent-quickstart-prompt" aria-label={copy.agentPromptLabel}
        value={prompt} readOnly rows={6} spellCheck={false} data-expanded={expanded || undefined} />
      <button type="button" className="agent-quickstart-toggle" aria-controls="agent-quickstart-prompt" aria-expanded={expanded}
        onClick={() => setExpanded(value => !value)}>
        {expanded ? <ChevronUp size={15} aria-hidden="true" /> : <ChevronDown size={15} aria-hidden="true" />}
        {expanded ? copy.agentCollapse : copy.agentExpand}
      </button>
    </div>
    <p className="agent-quickstart-note">
      <span>{noteBefore}<a href={pageHref(locale, 'account')}>{copy.agentNoteAccount}</a>{noteAfter}</span>
      <a className="agent-quickstart-catalog" href={catalogHref(locale, allProblems)}>
        {copy.agentNoteCatalog}<ArrowRight size={13} aria-hidden="true" />
      </a>
    </p>
  </section>
}
