import { useEffect, useRef, useState } from 'react'
import { ArrowUpRight, BadgeCheck, FilePenLine, IdCard, RefreshCw } from 'lucide-react'
import { orcidAccountView, readOrcidAccount, readPaperPreferences, savePaperPreferences, type PaperPreferences } from './account'
import type { Locale } from './locale'
import { messages } from './messages'

type Result = Awaited<ReturnType<typeof readOrcidAccount>> | 'sessionChanged' | 'error'

const saveErrors = {
  invalidName: 'paperInvalidName', invalidOrcid: 'paperInvalidOrcid', orcidNotLinked: 'paperNoLink',
  invalidPreferences: 'paperInvalid', conflict: 'paperConflict', saveError: 'paperSaveError',
}
type PaperState = 'loading' | 'readError' | 'sessionChanged' | {
  phase: 'ready' | 'saving' | 'saved' | keyof typeof saveErrors; value: PaperPreferences
}

function sessionChanged(cause: unknown) {
  return cause instanceof Error && ['signedOut', 'accountChanged', 'denied'].includes(cause.message)
}

// The account page keys this editor by confirmed subject. Rechecking or leaving
// the session drops the draft and cancels both reads and writes.
function usePaperPreferences(subject: string, invalidateBinding: () => void) {
  const [state, setState] = useState<PaperState>('loading')
  const [attempt, setAttempt] = useState(0)
  const saving = useRef<AbortController | null>(null)
  useEffect(() => {
    const controller = new AbortController()
    void readPaperPreferences(subject, controller.signal).then(value => {
      if (!controller.signal.aborted) setState({ phase: 'ready', value })
    }).catch(cause => {
      if (!controller.signal.aborted) setState(sessionChanged(cause) ? 'sessionChanged' : 'readError')
    })
    return () => {
      controller.abort()
      saving.current?.abort()
    }
  }, [subject, attempt])

  function reload() {
    setState('loading')
    setAttempt(previous => previous + 1)
  }

  function change(value: PaperPreferences) {
    setState({ phase: 'ready', value })
  }

  async function save() {
    if (saving.current || typeof state === 'string') return
    const { value } = state
    const controller = new AbortController()
    saving.current = controller
    setState({ phase: 'saving', value })
    try {
      const receipt = await savePaperPreferences(subject, value, controller.signal)
      if (!controller.signal.aborted) setState({ phase: 'saved', value: receipt })
    } catch (cause) {
      if (controller.signal.aborted) return
      if (sessionChanged(cause)) return setState('sessionChanged')
      const code = cause instanceof Error ? cause.message : ''
      const phase = Object.hasOwn(saveErrors, code) ? code as keyof typeof saveErrors : 'saveError'
      if (phase === 'orcidNotLinked') invalidateBinding()
      setState({ phase, value })
    } finally {
      saving.current = null
    }
  }
  return { state, reload, change, save }
}

export function PaperPreferencesForm({ copy, state, linkedOrcid, change, save, reload, refreshSession }:
  ReturnType<typeof usePaperPreferences> & {
    copy: Record<string, string>; linkedOrcid: string | null | undefined; refreshSession: () => void
  }) {
  const heading = <h2 id="paper-preferences" tabIndex={-1}><FilePenLine aria-hidden="true" />{copy.paperTitle}</h2>
  if (typeof state === 'string') {
    const session = state === 'sessionChanged'
    return <section className="account-card" aria-labelledby="paper-preferences">
      {heading}
      <div className="account-body">
        {state === 'loading' ? <p role="status">{copy.paperLoading}</p> : <>
          <p role="alert">{session ? copy.orcidSessionChanged : copy.paperReadError}</p>
          <button type="button" className="secondary-button" onClick={session ? refreshSession : reload}>
            <RefreshCw size={15} aria-hidden="true" />{session ? copy.check : copy.paperReload}
          </button>
        </>}
      </div>
    </section>
  }
  const { phase, value } = state
  const needsRead = phase === 'conflict' || phase === 'saveError'
  const disabled = phase === 'saving' || needsRead
  const missingLink = value.orcidSource === 'linked' && (!linkedOrcid || linkedOrcid !== value.orcid)
  const error = phase === 'ready' || phase === 'saving' || phase === 'saved' ? null : copy[saveErrors[phase]]
  return <section className="account-card" aria-labelledby="paper-preferences">
    {heading}
    <form className="account-body paper-preferences" autoComplete="off" onSubmit={event => {
      event.preventDefault()
      if (!disabled && !missingLink) void save()
    }}>
      <fieldset disabled={disabled} aria-describedby="paper-authorization">
        <legend>{copy.paperDefault}</legend>
        <div className="paper-options">
          {([['lean', copy.paperModeLean], ['paper', copy.paperModePaper], ['doi', copy.paperModeDoi]] as const).map(([mode, label]) =>
            <label key={mode}><input type="radio" name="mode" value={mode} checked={mode === value.mode}
              onChange={() => change({ ...value, mode })} />{label}</label>)}
        </div>
      </fieldset>
      <p id="paper-authorization">{copy.paperAuthorization}</p>
      <label className="paper-field">{copy.paperAuthor}
        <input type="text" name="authorName" dir="auto" value={value.authorName} readOnly={disabled}
          aria-invalid={phase === 'invalidName'} onChange={event => change({ ...value, authorName: event.target.value })} />
      </label>
      <fieldset disabled={disabled} aria-describedby="paper-orcid-hint">
        <legend>{copy.paperOrcid}</legend>
        <div className="paper-options">
          {([['none', copy.paperNone], ['linked', copy.paperLinked], ['manual', copy.paperManual]] as const).map(([orcidSource, label]) =>
            <label key={orcidSource}><input type="radio" name="orcidSource" value={orcidSource}
              disabled={orcidSource === 'linked' && !linkedOrcid} checked={value.orcidSource === orcidSource && !missingLink}
              onChange={() => change({ ...value, orcidSource, orcid: orcidSource === 'linked' ? linkedOrcid ?? null : null })} />
              {label}{orcidSource === 'linked' && linkedOrcid && <bdi translate="no">{linkedOrcid}</bdi>}
            </label>)}
        </div>
      </fieldset>
      {value.orcidSource === 'manual' && <label className="paper-field">{copy.paperManualId}
        <input type="text" name="orcid" dir="ltr" spellCheck={false} readOnly={disabled} value={value.orcid ?? ''}
          aria-invalid={phase === 'invalidOrcid'} onChange={event => change({ ...value, orcid: event.target.value })} />
      </label>}
      <p id="paper-orcid-hint">{copy.paperOrcidHint}</p>
      {missingLink && linkedOrcid !== undefined && !error && <p role="alert">{copy.paperNoLink}</p>}
      {error && <p role="alert">{error}</p>}
      {needsRead ? <button type="button" className="secondary-button" onClick={reload}>{copy.paperReload}</button>
        : <button type="submit" disabled={disabled || missingLink} className="primary-button">
          {phase === 'saving' ? copy.paperSaving : copy.paperSave}
        </button>}
      {phase === 'saved' && <p role="status">{copy.paperSaved}</p>}
    </form>
  </section>
}

export function OrcidAccount({ locale, subject, refreshSession }: {
  locale: Locale; subject: string; refreshSession: () => void
}) {
  const copy = messages(locale, 'account')
  const [marker] = useState(() => new URLSearchParams(location.search).get('orcid'))
  const [result, setResult] = useState<Result | null>(null)
  const [attempt, setAttempt] = useState(0)
  const heading = useRef<HTMLHeadingElement>(null)
  const preferences = usePaperPreferences(subject, () => setResult('error'))

  useEffect(() => {
    if (marker || location.hash === '#orcid-heading') {
      heading.current?.focus({ preventScroll: true })
      heading.current?.scrollIntoView({ block: 'start' })
    }
  }, [marker])

  useEffect(() => {
    const controller = new AbortController()
    void readOrcidAccount(subject, controller.signal).then(status => {
      if (!controller.signal.aborted) setResult(status)
    }).catch(cause => {
      if (controller.signal.aborted) return
      setResult(sessionChanged(cause) ? 'sessionChanged' : 'error')
    })
    return () => controller.abort()
  }, [subject, attempt])

  function retry() {
    setResult(null)
    setAttempt(value => value + 1)
  }

  const view = result && typeof result === 'object' ? orcidAccountView(result, locale, marker) : null
  const state = result === 'sessionChanged' ? 'sessionChanged' : preferences.state
  const binding = <section className="account-card" aria-labelledby="orcid-heading">
    <h2 id="orcid-heading" ref={heading} tabIndex={-1}><IdCard aria-hidden="true" />ORCID iD</h2>
    <div className="account-body">
      {!result && <p role="status">{copy.orcidChecking}</p>}
      {result === 'error' && <>
        <p role="alert">{copy.orcidLoadError}</p>
        <button type="button" className="secondary-button" onClick={retry}>
          <RefreshCw size={15} aria-hidden="true" />{copy.contributionsRetry}
        </button>
      </>}
      {view?.kind === 'disabled' && <p role="status">{copy.orcidUnavailable}</p>}
      {view?.kind === 'linked' && <>
        <a className="secondary-button" href={view.href} target="_blank" rel="noreferrer">
          <BadgeCheck size={16} aria-hidden="true" /><bdi translate="no">{view.orcid}</bdi><ArrowUpRight size={14} aria-hidden="true" />
        </a>
        <p role="status">{copy.orcidCredited.replace('{count}', view.reward.toLocaleString(locale))}</p>
      </>}
      {view?.kind === 'unlinked' && <>
        {view.notice && <p role="status">{copy[view.notice]}</p>}
        <p id="orcid-terms">{copy.orcidTerms.replace('{count}', view.reward.toLocaleString(locale))}</p>
        <form className="account-links" method="post" action={view.action}>
          <input type="hidden" name="subject" value={subject} />
          <button className="primary-button" type="submit" aria-describedby="orcid-terms">
            {copy.orcidConnect}<ArrowUpRight size={14} aria-hidden="true" />
          </button>
        </form>
      </>}
    </div>
  </section>
  return <>
    {state !== 'sessionChanged' && binding}
    <PaperPreferencesForm {...preferences} state={state} copy={copy} refreshSession={refreshSession}
      linkedOrcid={view?.kind === 'linked' ? view.orcid : view ? null : undefined} />
  </>
}
