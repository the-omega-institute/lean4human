import { useCallback, useLayoutEffect, useState } from 'react'
import { ArrowRight, Radio, RefreshCw } from 'lucide-react'
import { agentPromptModes, agentSkillsRepository, buildAgentParticipationPrompt } from './agentPrompt'
import type { AgentPromptMode } from './agentPrompt'
import { agentQuickstartId, pageHref } from './locale'
import type { Locale } from './locale'
import { messages } from './messages'
import { allProblems, catalogHref } from './problems'
import { readResearchPresence, type ResearchPresence } from './researchPresence'
import { SkillInvocation } from './SkillInvocation'
import { ResearchConsent } from './ResearchConsent'
import { usePaperRefresh } from './usePaperRefresh'

type Mode = AgentPromptMode | 'github' | 'private'
const modeCopy: Record<Mode, readonly [string, string]> = {
  github: ['agentModeGithub', 'agentModeGithubHint'],
  private: ['agentModePrivate', 'agentModePrivateHint'],
  research: ['agentModeResearch', 'agentModeResearchHint'],
  auto: ['agentModeAuto', 'agentModeAutoHint'],
  formalize: ['agentModeFormalize', 'agentModeFormalizeHint'],
  open: ['agentModeOpen', 'agentModeOpenHint'],
}

function ResearchSessions({ locale, copy }: { locale: Locale, copy: Record<string, string> }) {
  const [sample, setSample] = useState<ResearchPresence | 'loading' | 'unavailable'>('loading')
  const read = useCallback(async (signal: AbortSignal) => {
    try {
      const next = await readResearchPresence(signal)
      if (!signal.aborted) setSample(next)
    } catch (error) {
      if (!signal.aborted) setSample('unavailable')
      throw error
    }
  }, [])
  const retry = usePaperRefresh(read, true, 15_000)
  if (typeof sample === 'string') return <div className="research-sessions">
    {sample === 'loading' ? copy.sessionsLoading : <>
      <span role="status">{copy.sessionsUnavailable}</span>
      <button type="button" onClick={retry}><RefreshCw size={14} aria-hidden="true" />{copy.retry}</button>
    </>}
  </div>

  const numbers = new Intl.NumberFormat(locale)
  const clock = new Intl.DateTimeFormat(locale, { timeStyle: 'medium', hour12: false })
  const time = (stamp: string) => <time dateTime={stamp}>{clock.format(new Date(stamp))}</time>
  const names = new Map(sample.listedFamilies.map(name => [name.toLowerCase(), name]))
  return <div className="research-sessions">
    <div className="session-counts">
      <span><Radio size={16} aria-hidden="true" />{copy.sessionsTitle}</span>
      <div className="session-states">
        <span>{copy.sessionsOnline} <strong>{numbers.format(sample.online)}</strong></span>
        <span>{copy.sessionsWorking} <strong>{numbers.format(sample.working)}</strong></span>
        <span>{copy.sessionsWaiting} <strong>{numbers.format(sample.waiting)}</strong></span>
      </div>
      {time(sample.observedAt)}
    </div>
    <div className="session-models">
      {sample.families.length ? <>
        <span>{copy.sessionsModels}</span>
        {sample.families.map(row => <span key={row.family}>
          {names.get(row.family)} <strong>{numbers.format(row.sessions)}</strong>
        </span>)}
      </> : <span>{copy.sessionsHidden}</span>}
      {time(sample.familiesObservedAt)}
    </div>
    <details>
      <summary>{copy.sessionsHelp}</summary>
      <p>{copy.sessionsRule}</p>
      <p><strong>{copy.sessionsListed}</strong> {sample.listedFamilies.join(locale === 'zh' ? '、' : ', ')}</p>
    </details>
  </div>
}

export function AgentQuickstart({ locale, subject, needsGuestChoice, startGuestTask }: {
  locale: Locale; subject?: string | null; needsGuestChoice?: boolean; startGuestTask?: () => void
}) {
  const copy = messages(locale, 'home')
  const [choice, setChoice] = useState<Mode>()
  const guest = subject === null
  const modes: Mode[] = subject === undefined ? ['research', 'private'] : ['research', 'github', 'private', ...agentPromptModes.filter(mode => mode !== 'research')]
  const mode = needsGuestChoice || !choice || !modes.includes(choice) ? 'research' : choice
  const prompt = buildAgentParticipationPrompt(mode === 'github' || mode === 'private' ? 'research' : mode)
  const site = typeof window === 'undefined' ? undefined : window.location.origin
  const [label, hint] = modeCopy[mode]

  useLayoutEffect(() => {
    if (location.hash === '#' + agentQuickstartId) document.getElementById(agentQuickstartId)?.scrollIntoView()
  }, [locale])

  return <section className="agent-quickstart" id={agentQuickstartId} aria-labelledby="agent-quickstart-heading">
    <header className="agent-quickstart-intro">
      <h2 id="agent-quickstart-heading">
        <span className="hal-wordmark" role="img" aria-label="HAL Omega">HAL-<span>Ω</span></span>
        {copy.agentTitle}
      </h2>
      <p>{copy.agentSummary}</p>
      <details className="hal-guide">
        <summary>{copy.agentAbout}</summary>
        <p>{copy.agentRole} <a href={agentSkillsRepository}>{copy.agentInstall}</a></p>
      </details>
      <div className="agent-links">
        <a href={catalogHref(locale, allProblems)}>{copy.agentNoteCatalog}<ArrowRight size={14} aria-hidden="true" /></a>
        <a href={pageHref(locale, 'account')}>{copy.agentContributions}</a>
        <a href={pageHref(locale, 'account/agent-activity')}>{copy.agentActivity}</a>
      </div>
    </header>
    <div className="agent-workspace">
      <div className="agent-modes" role="group" aria-label={copy.agentModeLabel}>
        {modes.map(option => <button key={option} type="button" aria-pressed={option === mode}
          aria-describedby={option === mode ? 'agent-mode-hint' : undefined} onClick={() => {
            if (needsGuestChoice) startGuestTask?.()
            setChoice(option)
          }}>
          {copy[modeCopy[option][0]]}
        </button>)}
      </div>
      <p id="agent-mode-hint" className="agent-command-hint">{needsGuestChoice ? copy.agentSignedOut : copy[hint]}</p>
      {mode === 'research' ? <ResearchConsent key={subject === null ? 'guest' : subject === undefined ? 'pending' : 'user-' + subject} home locale={locale} subject={subject} />
        : <>
          {(guest || mode === 'github') && mode !== 'private' && <p className="agent-command-hint">
            {copy.agentPublicHint}{' '}<a href={copy.agentAgreementPath}>{copy.agentTerms}</a>
          </p>}
          <SkillInvocation key={mode} locale={locale} label={copy[label]}
            prompt={{ ...prompt, site, route: mode === 'private' ? 'private' : guest || mode === 'github' ? 'github' : 'account' }} />
        </>}
    </div>
    <ResearchSessions locale={locale} copy={copy} />
  </section>
}
