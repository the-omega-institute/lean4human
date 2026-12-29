import { useCallback, useLayoutEffect, useState } from 'react'
import { ArrowRight, Radio, RefreshCw } from 'lucide-react'
import { agentPromptModes, buildAgentParticipationPrompt, deliveryOptions } from './agentPrompt'
import type { AgentPromptMode, Delivery } from './agentPrompt'
import { agentQuickstartId, pageHref } from './locale'
import type { Locale } from './locale'
import { messages } from './messages'
import { allProblems, catalogHref } from './problems'
import { readResearchPresence, type ResearchPresence } from './researchPresence'
import { SkillInvocation } from './SkillInvocation'
import { ResearchConsent } from './ResearchConsent'
import { usePaperRefresh } from './usePaperRefresh'

type Mode = AgentPromptMode | 'github' | 'private' | 'account'
const modeCopy: Record<Mode, readonly [string, string]> = {
  account: ['agentModeAccount', 'agentModeAccountHint'],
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
  const [delivery, setDelivery] = useState<Delivery>('archive')
  const guest = subject === null
  const modes: Mode[] = ['research', 'github', 'private']
  if (subject !== undefined) modes.push(...agentPromptModes.filter(mode => mode !== 'research'))
  if (subject) modes.push('account')
  const mode = needsGuestChoice || (choice && !modes.includes(choice)) ? 'private' : choice ?? 'research'
  const prompt = buildAgentParticipationPrompt(mode === 'github' || mode === 'private' || mode === 'account' ? 'research' : mode)
  const site = typeof window === 'undefined' ? undefined : window.location.origin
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
        {modes.map(option => <button key={option} type="button" aria-pressed={option === mode}
          aria-describedby={option === mode ? 'agent-mode-hint' : undefined} onClick={() => {
            if (needsGuestChoice && option !== 'private') startGuestTask?.()
            setChoice(option)
          }}>
          {copy[modeCopy[option][0]]}
        </button>)}
      </div>
      <p id="agent-mode-hint" className="agent-command-hint">{needsGuestChoice ? copy.agentSignedOut : copy[hint]}</p>
      {mode === 'account' ? <ResearchConsent key={subject ?? ''} home locale={locale} subject={subject ?? undefined} />
        : mode === 'research' ? <>
          <div className="direct-delivery">
            <label>{copy.directScope}
              <select value={delivery} onChange={event => setDelivery(event.currentTarget.value as Delivery)}>
                {deliveryOptions.map(option => <option key={option} value={option}>{copy['delivery_' + option]}</option>)}
              </select>
            </label>
            <a href={copy.agentAgreementPath}>{copy.agentTerms}</a>
          </div>
          {delivery !== 'draft' && <p className="agent-command-hint">{copy.directPublic}</p>}
          <SkillInvocation key={delivery} locale={locale} label={copy[label]}
            prompt={{ ...prompt, site, route: 'direct', delivery }} />
        </>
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
