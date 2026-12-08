import { useLayoutEffect, useState } from 'react'
import { ArrowRight, Terminal } from 'lucide-react'
import { agentPromptModes, buildAgentParticipationPrompt } from './agentPrompt'
import type { AgentPromptMode } from './agentPrompt'
import { agentQuickstartId, pageHref } from './locale'
import type { Locale } from './locale'
import { messages } from './messages'
import { allProblems, catalogHref } from './problems'
import { SkillInvocation } from './SkillInvocation'

// Message keys for each prompt mode: [pill label, one-line description].
const modeCopy: Record<AgentPromptMode, readonly [string, string]> = {
  auto: ['agentModeAuto', 'agentModeAutoHint'],
  formalize: ['agentModeFormalize', 'agentModeFormalizeHint'],
  open: ['agentModeOpen', 'agentModeOpenHint'],
}

export function AgentQuickstart({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'home')
  const [mode, setMode] = useState<AgentPromptMode>('auto')
  const prompt = buildAgentParticipationPrompt(locale, mode)
  const [noteBefore, noteAfter = ''] = copy.agentNote.split('{account}')

  useLayoutEffect(() => {
    if (location.hash === '#' + agentQuickstartId) document.getElementById(agentQuickstartId)?.scrollIntoView()
  }, [locale])

  return <section className="agent-quickstart" id={agentQuickstartId} aria-labelledby="agent-quickstart-heading">
    <header className="agent-quickstart-header">
      <div className="agent-quickstart-intro">
        <p className="agent-quickstart-eyebrow engraved-label"><Terminal size={14} strokeWidth={2} aria-hidden="true" />{copy.agentEyebrow}</p>
        <h2 id="agent-quickstart-heading">{copy.agentTitle}</h2>
        <p className="agent-quickstart-summary">{copy.agentSummary}</p>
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
    <SkillInvocation key={prompt} locale={locale} prompt={prompt} label={copy[modeCopy[mode][0]]} />
    <p className="agent-quickstart-note">
      <span>{noteBefore}<a href={pageHref(locale, 'account')}>{copy.agentNoteAccount}</a>{noteAfter}</span>
      <a className="agent-quickstart-catalog" href={catalogHref(locale, allProblems)}>
        {copy.agentNoteCatalog}<ArrowRight size={13} aria-hidden="true" />
      </a>
    </p>
  </section>
}
