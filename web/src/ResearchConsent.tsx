import { useEffect, useRef, useState } from 'react'
import { ChevronDown, ShieldCheck, Square, SquareCheck } from 'lucide-react'
import agreement from '../../api/src/research-agreement.json'
import {
  guestDraft, homeResearchChoice, readResearchConsent, rememberGuestDraft,
  rememberResearchLogin, researchBylineCandidate, saveResearchConsent, signInHref,
  type ResearchDecision,
} from './account'
import {
  buildAgentParticipationPrompt, buildGoalPrompt, bylineName, communityTasks, researchScopes, validResearchScopes,
  type ResearchByline, type ResearchScope,
} from './agentPrompt'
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
type Mandate = { scopes: ResearchScope[]; byline?: ResearchByline }
const blank = { name: '', orcid: '' }

export function ResearchConsent({ locale, subject, home }: Props) {
  const copy = messages(locale, 'home')
  const t = terms(locale)
  const pending = useRef<AbortController | null>(null)
  const writing = useRef(false)
  const dialog = useRef<HTMLDialogElement>(null)
  const lookup = useRef<AbortController | null>(null)
  const updates = useRef<BroadcastChannel | null>(null)
  const retry = useRef<HTMLButtonElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const body = useRef<HTMLDivElement>(null)
  const [adjust, setAdjust] = useState(false)
  const guest = home === true && subject === null
  const [author, setAuthor] = useState(blank)
  const [restored, setRestored] = useState(false)
  const [community, setCommunity] = useState(false)
  const [accepted, setAccepted] = useState<ReturnType<typeof homeResearchChoice> & { community: boolean }>()
  const [copyNumber, setCopyNumber] = useState(0)
  const [record, setRecord] = useState<ResearchDecision>()
  const [draft, setDraft] = useState<ResearchScope[]>([...researchScopes])
  const [confirmed, setConfirmed] = useState(false)
  const [status, setStatus] = useState<'reading' | 'ready' | 'saving' | 'unknown' | 'saved' | 'stopped'>(guest ? 'ready' : 'reading')
  const [attempt, setAttempt] = useState(0)

  useEffect(() => {
    if (!subject) return
    rememberGuestDraft()
    try {
      const channel = new BroadcastChannel('lean4human:research-consent')
      updates.current = channel
      channel.onmessage = () => {
        setAccepted(undefined)
        dialog.current?.close()
        setAttempt(n => n + 1)
      }
    } catch { /* The session also refreshes on visibility changes. */ }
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
    return () => {
      pending.current?.abort()
      lookup.current?.abort()
      updates.current?.close()
      updates.current = null
    }
  }, [subject, attempt])

  useEffect(() => {
    if (status === 'unknown' && (record || attempt)) retry.current?.focus()
    if (status === 'saved' || status === 'stopped' || (attempt && status === 'ready')) {
      trigger.current?.focus()
    }
  }, [status, attempt, record])

  const busy = !guest && (status === 'reading' || status === 'saving')
  const ready = !busy && status !== 'unknown' && !!record
  const active = ready && !!record.scopes.length
  const canEdit = guest || ready
  const selected = (scope: ResearchScope) => draft.includes(scope)
  const includeName = home && selected('github')
  const choice = home ? homeResearchChoice(draft, author, guest) : undefined
  const proposal = choice?.mandate ?? { scopes: draft }
  const valid = validResearchScopes(proposal.scopes) && !proposal.error
  const tasks = home && communityTasks(proposal.scopes, copy)
  const changed = !record || JSON.stringify(record.scopes) !== JSON.stringify(proposal.scopes)
  const canConfirm = home || changed
  const full = proposal.scopes.length === researchScopes.length
  const unnamed = includeName && bylineName(author.name) === ''
  // An older account decision authorizes purposes but has no confirmed name for the clipboard.
  const current = canEdit && accepted ? accepted.mandate
    : active && !record.scopes.includes('github') ? { scopes: record.scopes } : undefined
  const task = (mandate?: Mandate, community = false) => ({
    ...buildAgentParticipationPrompt('research'), researchScopes: mandate?.scopes ?? [], byline: mandate?.byline,
    community,
    site: typeof window === 'undefined' ? undefined : window.location.origin,
  })
  const time = (at: number) => formatEventTime(locale, new Date(at).toISOString())

  async function change(stop: boolean) {
    if (writing.current || !canEdit || (!stop && !(confirmed && valid && canConfirm))) return
    if (guest && choice) {
      rememberGuestDraft(proposal.byline)
      setAccepted({ ...choice, community })
      setCopyNumber(n => n + 1)
      dialog.current?.close()
      return
    }
    if (!subject || !record) return
    writing.current = true
    pending.current?.abort()
    const controller = new AbortController()
    pending.current = controller
    setStatus('saving')
    setConfirmed(false)
    try {
      const saved = stop || changed
        ? await saveResearchConsent(subject, record, stop ? [] : proposal.scopes, controller.signal)
        : await readResearchConsent(subject, controller.signal)
      if (controller.signal.aborted) return
      if (!stop && !changed && (record.revision !== saved.revision || record.termsDigest !== saved.termsDigest ||
        JSON.stringify(saved.scopes) !== JSON.stringify(proposal.scopes))) throw new Error('unconfirmed')
      setRecord(saved)
      setDraft(saved.scopes)
      if (choice && !stop) {
        setAccepted({ ...choice, community })
        setCopyNumber(n => n + 1)
      }
      if (stop || changed) updates.current?.postMessage('refresh')
      setStatus(stop ? 'stopped' : 'saved')
    } catch {
      // A lost response may have committed. Re-read it before permitting any retry.
      setAccepted(undefined)
      if (!controller.signal.aborted) setStatus('unknown')
    } finally {
      writing.current = false
      dialog.current?.close()
    }
  }

  function prefill(scopes: ResearchScope[], name: string) {
    if (!home || !subject || !scopes.includes('github') || name || lookup.current) return
    const request = new AbortController()
    lookup.current = request
    void researchBylineCandidate(subject, request.signal).then(candidate => {
      if (!request.signal.aborted) setAuthor(candidate)
    }, () => { /* Manual entry remains available. Identity is checked again at confirmation. */ })
  }

  function selectScopes(scopes: ResearchScope[]) {
    if (selected('proof') !== scopes.includes('proof') || selected('inventory') !== scopes.includes('inventory')) {
      setCommunity(false)
    }
    setDraft(scopes)
    setConfirmed(false)
    prefill(scopes, author.name)
  }

  function clearGuest() {
    rememberGuestDraft()
    setRestored(false)
    setAuthor(blank)
    setConfirmed(false)
    setAccepted(undefined)
  }

  function cancelPrefill() {
    lookup.current?.abort()
    lookup.current = null
  }

  function openTerms() {
    if (!canEdit) return
    cancelPrefill()
    // A prior choice can initialize the editor, but only current scopes authorize work.
    const previous = accepted?.editScopes ?? record?.history.at(-1)?.scopes
    const scopes = previous?.length ? previous : [...researchScopes]
    setDraft(scopes)
    const stored = guest && !accepted ? guestDraft() : undefined
    setRestored(!!stored)
    const initial = accepted?.mandate.byline ?? stored ?? blank
    setAuthor(initial)
    setCommunity(accepted?.community ?? false)
    prefill(scopes, initial.name)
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
    openTerms()
  }, [home, ready, active])

  const recover = <span role="alert">{copy.researchUnknown}{' '}
    <button ref={retry} type="button" onClick={() => setAttempt(n => n + 1)}>{copy.researchRead}</button>
  </span>
  const editor = (guest || subject) && <dialog ref={dialog} className="research-dialog" aria-labelledby="research-dialog-title"
    onCancel={event => { if (writing.current) event.preventDefault() }}
    onClose={event => {
      // A queued close event can arrive after a keyboard user has reopened the dialog.
      if (event.currentTarget.open) return
      cancelPrefill()
      setConfirmed(false)
      setAuthor(blank)
    }}>
    <header>
      <h2 id="research-dialog-title">{t.title}</h2>
      <a href={termsHref(locale)} target="_blank" rel="noreferrer">{copy.researchTerms} · {agreement.version}</a>
    </header>
    <div ref={body} className="research-body">
      <div className="research-scope-bar">
        <strong>{full ? copy.researchFull : copy.researchScope}</strong>
        {adjust && draft.length !== researchScopes.length && <button type="button" disabled={!canEdit}
          onClick={() => selectScopes([...researchScopes])}>{copy.researchAll}</button>}
        <button type="button" disabled={!canEdit} aria-expanded={adjust}
          onClick={() => setAdjust(!adjust)}>{adjust ? copy.researchCollapse : copy.researchAdjust}</button>
      </div>
      {adjust ? <fieldset disabled={!canEdit}>
        <legend>{copy.researchBase}</legend>
        {researchScopes.map(scope => <label key={scope}>
          <input type="checkbox" checked={selected(scope)} onChange={event => {
            const checked = event.currentTarget.checked
            selectScopes(researchScopes.filter(item => item === scope ? checked : selected(item)))
          }} />
          <span>{t[scope]}</span>
        </label>)}
      </fieldset> : full ? <ul className="research-overview">
        <li>{copy.researchWork}</li>
        <li>{copy.researchPaper}</li>
        <li>{copy.researchDeposit}</li>
      </ul> : <ul>
        {proposal.scopes.map(scope => <li key={scope}>{t[scope]}</li>)}
      </ul>}
      {tasks && <div className="research-community">
        <button type="button" role="switch" aria-checked={community} aria-describedby="community-help"
          disabled={!canEdit || !valid} onClick={() => {
            setCommunity(!community)
            setConfirmed(false)
          }}>
          {copy.communityToggle}
        </button>
        <p id="community-help">{copy.communityHint.replace('{tasks}', tasks)}</p>
      </div>}
      {includeName && <div className="research-byline">
        <label>{copy.researchName}
          <input type="text" autoComplete="off" disabled={!canEdit}
            value={author.name} placeholder={copy.researchNameHint}
            onChange={event => {
              lookup.current?.abort()
              setConfirmed(false)
              const name = event.currentTarget.value
              setAuthor({ name, orcid: bylineName(name) === '' ? '' : author.orcid })
            }} />
        </label>
        <label>{copy.researchOrcid}
          <input type="text" dir="ltr" autoComplete="off" spellCheck={false} disabled={!canEdit || unnamed}
            placeholder="XXXX-XXXX-XXXX-XXXX"
            value={author.orcid} onChange={event => {
              lookup.current?.abort()
              setConfirmed(false)
              setAuthor({ ...author, orcid: event.currentTarget.value })
            }} />
        </label>
        <span>{unnamed ? copy.researchNoName : copy.researchDisclosure}</span>
      </div>}
      {proposal.error === 'invalidName' && <p role="alert">{copy.researchInvalidName}</p>}
      {proposal.error === 'invalidOrcid' && <p role="alert">{copy.researchInvalidOrcid}</p>}
      {restored && <button type="button" className="research-login" onClick={clearGuest}>{copy.researchClearDraft}</button>}
      {home && <p>{guest ? copy.researchGuest : copy.researchAccount}</p>}
      {guest && <button type="button" className="research-login" onClick={() => {
        rememberResearchLogin()
        location.assign(signInHref(locale))
      }}>{copy.researchSignin}</button>}
      <p>{t.summary}</p>
      <p>{copy.researchReview}</p>
      {home && valid && <details className="research-preview">
        <summary>{copy.researchPreview}</summary>
        <p>{buildGoalPrompt(task(proposal, community), copy).text}</p>
      </details>}
      {canConfirm && <label className="research-confirm">
        <input type="checkbox" disabled={!canEdit || !valid} checked={confirmed}
          onChange={event => {
            // A late preference must not turn a confirmed blank into permission to publish.
            lookup.current?.abort()
            setConfirmed(event.currentTarget.checked)
          }} />
        <span>{t.accept}</span>
      </label>}
    </div>
    <footer>
      <button type="button" className="secondary-button" disabled={busy}
        onClick={() => dialog.current?.close()}>{canConfirm ? copy.researchCancel : copy.researchClose}</button>
      {canConfirm && <button type="button" className="primary-button" disabled={!canEdit || !confirmed || !valid}
        onClick={() => void change(false)}>{status === 'saving' ? copy.researchSaving : home ? copy.researchGrant : copy.researchSave}</button>}
    </footer>
  </dialog>

  if (home) return <section className="research-consent research-home" aria-label={copy.researchMandate}>
    <div className="research-entry">
      {subject === undefined ? <span role="status">{copy.researchChecking}</span>
        : status === 'unknown' ? recover
        : <button ref={trigger} type="button" aria-haspopup="dialog" disabled={!canEdit} onClick={openTerms}>
          {current ? <SquareCheck size={17} aria-hidden="true" /> : <Square size={17} aria-hidden="true" />}
          {busy ? copy.researchChecking : current || active ? copy.researchEdit : copy.researchOpen}</button>}
      {active && <a href={pageHref(locale, 'account/settings') + '#research-consent'}>{copy.researchEnabled}</a>}
      {guest && accepted && <button type="button" onClick={() => {
        clearGuest()
        trigger.current?.focus()
      }}>{copy.researchClear}</button>}
    </div>
    {editor}
    <SkillInvocation key={current ? copyNumber : 'base'} locale={locale} label={copy.agentModeResearch}
      copyAfterSave={current && copyNumber ? copyNumber : undefined}
      prompt={task(current, accepted?.community)} />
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
