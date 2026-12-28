import { useEffect, useRef, useState } from 'react'
import agreement from '../../api/src/research-agreement.json'
import {
  readResearchConsent, saveResearchConsent, signInHref,
  type ResearchDecision,
} from './account'
import { buildAgentParticipationPrompt, researchScopes, type ResearchScope } from './agentPrompt'
import { formatEventTime, pageHref, type Locale } from './locale'
import { messages } from './messages'
import { SkillInvocation } from './SkillInvocation'

const terms = (locale: Locale) => agreement[locale === 'zh' ? 'zh' : 'en']
const termsHref = (locale: Locale) => pageHref(locale, 'papers') + '#contribution-terms'

export function ResearchAgreement({ locale }: { locale: Locale }) {
  const t = terms(locale)
  return <>
    <p><strong>{agreement.version}</strong> · <a href={termsHref(locale === 'zh' ? 'en' : 'zh')}>
      {locale === 'zh' ? 'English' : '简体中文'}</a></p>
    <p>{t.accept}</p>
    <ul>{researchScopes.map(scope => <li key={scope}><code>{scope}</code> · {t[scope]}</li>)}</ul>
    {t.paragraphs.map(paragraph => <p key={paragraph}>{paragraph}</p>)}
    <p><a href={'mailto:' + agreement.contact}>{agreement.contact}</a></p>
  </>
}

type Props = { locale: Locale; subject?: string; home?: boolean }

export function ResearchConsent({ locale, subject, home }: Props) {
  const copy = messages(locale, 'home')
  const t = terms(locale)
  const pending = useRef<AbortController | null>(null)
  const [record, setRecord] = useState<ResearchDecision>()
  const [draft, setDraft] = useState<ResearchScope[]>([])
  const [confirmed, setConfirmed] = useState(false)
  const [status, setStatus] = useState<'reading' | 'ready' | 'saving' | 'unknown' | 'saved' | 'stopped'>('reading')
  const [attempt, setAttempt] = useState(0)

  useEffect(() => {
    if (!subject) return
    const controller = new AbortController()
    pending.current = controller
    setStatus('reading')
    void readResearchConsent(subject, controller.signal).then(value => {
      if (controller.signal.aborted) return
      if (value.termsDigest !== import.meta.env.VITE_RESEARCH_DIGEST) {
        setStatus('unknown')
        return
      }
      setRecord(value)
      setDraft(value.scopes)
      setConfirmed(false)
      setStatus('ready')
    }, () => { if (!controller.signal.aborted) setStatus('unknown') })
    return () => pending.current?.abort()
  }, [subject, attempt])

  const busy = status === 'reading' || status === 'saving'
  const ready = !!record && !busy && status !== 'unknown'
  const active = ready && !!record.scopes.length
  const changed = !!record && JSON.stringify(record.scopes) !== JSON.stringify(draft)
  const selected = (scope: ResearchScope) => draft.includes(scope)
  const valid = selected('research') && (!selected('joint') || selected('paper')) &&
    (!selected('github') || selected('identity') && selected('transfer') && selected('paper')) &&
    (!selected('zenodo') || selected('github') && selected('joint'))
  const current = active && !changed ? record.scopes : []
  const time = (at: number) => formatEventTime(locale, new Date(at).toISOString())
  const list = (scopes: ResearchScope[]) => scopes.map(scope => t[scope]).join(locale === 'zh' ? '、' : ' · ')

  async function change(stop: boolean) {
    if (!subject || !record || !ready || (!stop && !(confirmed && valid && changed))) return
    pending.current?.abort()
    const controller = new AbortController()
    pending.current = controller
    setStatus('saving')
    setConfirmed(false)
    try {
      const saved = await saveResearchConsent(subject, record, stop ? [] : draft, controller.signal)
      if (controller.signal.aborted) return
      setRecord(saved)
      setDraft(saved.scopes)
      setStatus(stop ? 'stopped' : 'saved')
    } catch {
      // A lost response may have committed. Re-read it before permitting any retry.
      if (!controller.signal.aborted) setStatus('unknown')
    }
  }

  return <section className="research-consent" aria-label={copy.researchMandate}>
    <header><strong>{copy.researchMandate}</strong>
      <a href={termsHref(locale)} target="_blank" rel="noreferrer">{t.title} · {agreement.version}</a>
    </header>
    <p>{t.summary}</p>
    {home && !current.length && <p>{copy.researchRestricted}</p>}
    {subject && <div role="status">
      {busy && copy.researchChecking}
      {status === 'unknown' && <>{copy.researchUnknown}{' '}
        <button type="button" onClick={() => setAttempt(n => n + 1)}>{copy.researchRead}</button></>}
      {status === 'saved' && copy.researchSaved}
      {status === 'stopped' && copy.researchStopped}
      {ready && (active
        ? <p>{copy.researchActive} · {record.changedAt && time(record.changedAt)} · {list(record.scopes)}</p>
        : status !== 'stopped' && <p>{record.history.at(-1)?.scopes.length ? copy.researchOutdated : copy.researchNone}</p>)}
    </div>}
    {!subject && <a href={signInHref(locale)}>{copy.researchSignin}</a>}
    <details open={!home || undefined}>
      <summary>{copy.researchChoose}</summary>
      <fieldset disabled={!subject || !ready}>
        <legend>{copy.researchBase}</legend>
        {researchScopes.map(scope => <label key={scope}>
          <input type="checkbox" checked={selected(scope)} onChange={event => {
            const checked = event.currentTarget.checked
            setDraft(researchScopes.filter(item => item === scope ? checked : selected(item)))
            setConfirmed(false)
            setStatus('ready')
          }} />
          <span>{t[scope]}</span>
        </label>)}
      </fieldset>
    </details>
    {(!active || changed) && <label className="research-confirm">
      <input type="checkbox" disabled={!subject || !ready || !valid} checked={confirmed}
        onChange={event => setConfirmed(event.currentTarget.checked)} />
      <span>{t.accept}</span>
    </label>}
    <div className="research-actions">
      {subject && changed && draft.length > 0 && <button type="button" className="primary-button"
        disabled={!ready || !confirmed || !valid} onClick={() => void change(false)}>
        {home ? copy.researchGrant : copy.researchSave}</button>}
      {active && <button type="button" className="secondary-button" onClick={() => void change(true)}>{copy.researchStop}</button>}
      {home && subject && <a href={pageHref(locale, 'account/settings')}>{copy.researchManage}</a>}
    </div>
    {!home && ready && !!record.history.length && <details>
      <summary>{copy.researchHistory}</summary>
      <ol>{record.history.map(event => <li key={event.revision}>
        {time(event.changedAt)} · {event.termsVersion} · {event.scopes.length ? list(event.scopes) : copy.researchWithdrawn}
      </li>)}</ol>
      <p>{copy.researchEffect}</p>
    </details>}
    {home && <SkillInvocation locale={locale} label={copy.agentModeResearch}
      copyAfterSave={status === 'saved' ? record?.revision : undefined}
      prompt={{ ...buildAgentParticipationPrompt('research'), researchScopes: current,
        site: typeof window === 'undefined' ? undefined : window.location.origin }} />}
  </section>
}
