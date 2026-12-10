import { useLayoutEffect, useState } from 'react'
import { ArrowRight } from 'lucide-react'
import { agentPromptModes, buildAgentParticipationPrompt } from './agentPrompt'
import type { AgentPromptMode } from './agentPrompt'
import { agentQuickstartId, pageHref } from './locale'
import type { Locale } from './locale'
import { messages } from './messages'
import { allProblems, catalogHref } from './problems'
import { SkillInvocation } from './SkillInvocation'

const modeCopy: Record<AgentPromptMode, readonly [string, string]> = {
  research: ['agentModeResearch', 'agentModeResearchHint'],
  auto: ['agentModeAuto', 'agentModeAutoHint'],
  formalize: ['agentModeFormalize', 'agentModeFormalizeHint'],
  open: ['agentModeOpen', 'agentModeOpenHint'],
}

export function AgentQuickstart({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'home')
  const [mode, setMode] = useState<AgentPromptMode>(agentPromptModes[0])
  const prompt = buildAgentParticipationPrompt(locale, mode)
  const [label, hint] = modeCopy[mode]

  useLayoutEffect(() => {
    if (location.hash === '#' + agentQuickstartId) document.getElementById(agentQuickstartId)?.scrollIntoView()
  }, [locale])

  return <section className="agent-quickstart" id={agentQuickstartId} aria-labelledby="agent-quickstart-heading">
    <header className="agent-quickstart-intro">
      <h2 id="agent-quickstart-heading">{copy.agentTitle}</h2>
      <p>{copy.agentSummary}</p>
      <div className="agent-links">
        <a href={catalogHref(locale, allProblems)}>{copy.agentNoteCatalog}<ArrowRight size={14} aria-hidden="true" /></a>
        <a href={pageHref(locale, 'account')}>{copy.agentContributions}</a>
      </div>
    </header>
    <div className="agent-workspace">
      <div className="agent-modes" role="group" aria-label={copy.agentModeLabel}>
        {agentPromptModes.map(option => <button key={option} type="button" aria-pressed={option === mode}
          aria-describedby={option === mode ? 'agent-mode-hint' : undefined} onClick={() => setMode(option)}>
          {copy[modeCopy[option][0]]}
        </button>)}
      </div>
      <p id="agent-mode-hint" className="agent-command-hint">{copy[hint]}</p>
      <SkillInvocation key={prompt} locale={locale} prompt={prompt} label={copy[label]} />
    </div>
  </section>
}
