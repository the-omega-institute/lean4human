import { useEffect, useRef, useState } from 'react'
import { ChevronDown, ShieldCheck, Square, SquareCheck } from 'lucide-react'
import agreement from '../../api/src/research-agreement.json'
import {
  readResearchConsent, rememberResearchLogin, saveResearchConsent, signInHref,
  type ResearchDecision,
} from './account'
import { buildAgentParticipationPrompt, researchScopes, validResearchScopes, type ResearchScope } from './agentPrompt'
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
    <ul>{researchScopes.map(scope => <li key={scope}>{t[scope]}</li>)}</ul>
    {t.paragraphs.map(paragraph => <p key={paragraph}>{paragraph}</p>)}
    <p><a href={'mailto:' + agreement.contact}>{agreement.contact}</a></p>
  </>
}

type Props = { locale: Locale; subject?: string | null; home?: boolean }

export function ResearchConsent({ locale, subject, home }: Props) {
  const copy = messages(locale, 'home')
  const t = terms(locale)
  const pending = useRef<AbortController | null>(null)
  const writing = useRef(false)
  const dialog = useRef<HTMLDialogElement>(null)
  const manage = useRef<HTMLAnchorElement>(null)
  const retry = useRef<HTMLButtonElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const body = useRef<HTMLDivElement>(null)
  const [adjust, setAdjust] = useState(false)
  const [interested, setInterested] = useState(false)
  const [record, setRecord] = useState<ResearchDecision>()
  const [draft, setDraft] = useState<ResearchScope[]>([...researchScopes])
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

  useEffect(() => {
    if (status === 'unknown' && (record || attempt)) retry.current?.focus()
    if (status === 'saved' || status === 'stopped' || (attempt && status === 'ready')) {
      (manage.current ?? trigger.current)?.focus()
    }
  }, [status, attempt, record])

  const busy = status === 'reading' || status === 'saving'
  const ready = !!record && !busy && status !== 'unknown'
  const active = ready && !!record.scopes.length
  const changed = !record || JSON.stringify(record.scopes) !== JSON.stringify(draft)
  const full = draft.length === researchScopes.length
  const selected = (scope: ResearchScope) => draft.includes(scope)
  const valid = validResearchScopes(draft)
  const current = active ? record.scopes : []
  const time = (at: number) => formatEventTime(locale, new Date(at).toISOString())

  async function change(stop: boolean) {
    if (writing.current || !subject || !record || !ready || (!stop && !(confirmed && valid && changed))) return
    writing.current = true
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
    } finally {
      writing.current = false
      dialog.current?.close()
    }
  }

  function openTerms() {
    if (!ready) return
    // A prior choice can initialize the editor, but only current scopes authorize work.
    const previous = record.history.at(-1)?.scopes
    setDraft(previous?.length ? previous : [...researchScopes])
    setAdjust(false)
    setConfirmed(false)
    dialog.current?.showModal()
    if (body.current) body.current.scrollTop = 0
  }

  useEffect(() => {
    if (!home || !ready) return
    const url = new URL(location.href)
    if (url.searchParams.get('research') !== 'confirm') return
    url.searchParams.delete('research')
    history.replaceState(history.state, '', url)
    if (!active) openTerms()
  }, [home, ready, active])

  const recover = <span role="alert">{copy.researchUnknown}{' '}
    <button ref={retry} type="button" onClick={() => setAttempt(n => n + 1)}>{copy.researchRead}</button>
  </span>
  const editor = subject && <dialog ref={dialog} className="research-dialog" aria-labelledby="research-dialog-title"
    onCancel={event => { if (writing.current) event.preventDefault() }}
    onClose={() => setConfirmed(false)}>
    <header>
      <h2 id="research-dialog-title">{t.title}</h2>
      <a href={termsHref(locale)} target="_blank" rel="noreferrer">{copy.researchTerms} · {agreement.version}</a>
    </header>
    <div ref={body} className="research-body">
      <div className="research-scope-bar">
        <strong>{full ? copy.researchFull : copy.researchScope}</strong>
        <button type="button" disabled={!ready} aria-expanded={adjust}
          onClick={() => setAdjust(!adjust)}>{adjust ? copy.researchCollapse : copy.researchAdjust}</button>
      </div>
      {adjust ? <fieldset disabled={!ready}>
        <legend>{copy.researchBase}</legend>
        {researchScopes.map(scope => <label key={scope}>
          <input type="checkbox" checked={selected(scope)} onChange={event => {
            const checked = event.currentTarget.checked
            setDraft(researchScopes.filter(item => item === scope ? checked : selected(item)))
            setConfirmed(false)
          }} />
          <span>{t[scope]}</span>
        </label>)}
      </fieldset> : full ? <ul className="research-overview">
        <li>{copy.researchWork}</li>
        <li>{copy.researchPaper}</li>
        <li>{copy.researchDeposit}</li>
      </ul> : <ul>
        {draft.map(scope => <li key={scope}>{t[scope]}</li>)}
      </ul>}
      {!valid && !adjust && <p role="alert">{copy.researchBase}</p>}
      <p>{t.summary}</p>
      <p>{copy.researchReview}</p>
      {changed && <label className="research-confirm">
        <input type="checkbox" disabled={!ready || !valid} checked={confirmed}
          onChange={event => setConfirmed(event.currentTarget.checked)} />
        <span>{t.accept}</span>
      </label>}
    </div>
    <footer>
      <button type="button" className="secondary-button" disabled={busy}
        onClick={() => dialog.current?.close()}>{changed ? copy.researchCancel : copy.researchClose}</button>
      {changed && <button type="button" className="primary-button" disabled={!ready || !confirmed || !valid}
        onClick={() => void change(false)}>{status === 'saving' ? copy.researchSaving : home ? copy.researchGrant : copy.researchSave}</button>}
    </footer>
  </dialog>

  if (home) return <section className="research-consent research-home" aria-label={copy.researchMandate}>
    <div className="research-entry">
      {subject === null ? <>
        <label className="research-interest">
          <input type="checkbox" checked={interested} onChange={event => setInterested(event.currentTarget.checked)} />
          {copy.researchInterest}
        </label>
        <a href={termsHref(locale)} target="_blank" rel="noreferrer">{copy.agentTerms}</a>
        <button type="button" className="primary-button" disabled={!interested} onClick={() => {
          rememberResearchLogin()
          location.assign(signInHref(locale))
        }}>{copy.researchSignin}</button>
      </> : subject === undefined ? <span role="status">{copy.researchChecking}</span>
        : status === 'unknown' ? recover
        : active ? <a ref={manage} href={pageHref(locale, 'account/settings') + '#research-consent'}>
          <SquareCheck size={17} aria-hidden="true" />{copy.researchEnabled}</a>
        : <button ref={trigger} type="button" aria-haspopup="dialog" disabled={!ready} onClick={openTerms}>
          <Square size={17} aria-hidden="true" />{busy ? copy.researchChecking : copy.researchOpen}</button>}
    </div>
    {editor}
    {active && <SkillInvocation locale={locale} label={copy.agentModeResearch}
      copyAfterSave={status === 'saved' ? record?.revision : undefined}
      prompt={{ ...buildAgentParticipationPrompt('research'), researchScopes: current,
        site: typeof window === 'undefined' ? undefined : window.location.origin }} />}
  </section>

  return <section id="research-consent" tabIndex={-1} className="account-card research-consent" aria-labelledby="research-consent-heading">
    <h2 id="research-consent-heading"><ShieldCheck aria-hidden="true" />{copy.researchMandate}</h2>
    <div className="account-body">
      <div role="status" className="research-status">
        {busy && (status === 'saving' ? copy.researchSaving : copy.researchChecking)}
        {status === 'unknown' && recover}
        {ready && (active ? <>
          <strong>{status === 'saved' ? copy.researchSaved : copy.researchActive}</strong>
          <span>{record.scopes.length === researchScopes.length ? copy.researchFull : copy.researchLimited}</span>
          {record.changedAt && <time dateTime={new Date(record.changedAt).toISOString()}>{time(record.changedAt)}</time>}
        </> : status === 'stopped' ? copy.researchStopped
          : record.history.at(-1)?.scopes.length ? copy.researchOutdated : copy.researchNone)}
      </div>
      {ready && <div className="research-actions">
        <button ref={trigger} type="button" className="secondary-button" aria-haspopup="dialog" onClick={openTerms}>
          {active ? copy.researchChoose : copy.researchOpen}
        </button>
        {active && <button type="button" className="research-stop" onClick={() => void change(true)}>{copy.researchStop}</button>}
      </div>}
      {ready && <div className="research-records">
        <a href={termsHref(locale)} target="_blank" rel="noreferrer">{copy.researchTerms} · {agreement.version}</a>
        {!!record.history.length && <details>
          <summary>{copy.researchHistory}<ChevronDown size={14} aria-hidden="true" /></summary>
          <ol>{record.history.map(event => <li key={event.revision}>
            <time dateTime={new Date(event.changedAt).toISOString()}>{time(event.changedAt)}</time> · {event.termsVersion}
            {!event.scopes.length ? <> · {copy.researchWithdrawn}</>
              : event.termsVersion === record.termsVersion && event.termsDigest === record.termsDigest
                ? <ul>{event.scopes.map(scope => <li key={scope}>{t[scope]}</li>)}</ul>
                : <p>{copy.researchPreviousCodes} · <code>{event.scopes.join(', ')}</code></p>}
          </li>)}</ol>
          <p>{copy.researchEffect}</p>
        </details>}
      </div>}
      {editor}
    </div>
  </section>
}
