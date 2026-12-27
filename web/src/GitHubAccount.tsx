import { useCallback, useEffect, useRef, useState } from 'react'
import { BookCheck, CircleStop, Link2, RefreshCw, ToggleLeft, ToggleRight, Unlink2 } from 'lucide-react'
import {
  accountChannelName, leaderboardEditor, requestGitHubAccount, type GitHubAccountStatus, type RankingState,
} from './account'
import { AccountContributions } from './AccountContributions'
import { pageHref, type Locale } from './locale'
import { messages } from './messages'

type GitHubIdentity = GitHubAccountStatus['identity']

export function LeaderboardControl({ copy, state, disabled, toggle, reload, refreshSession, refreshBinding }: {
  copy: Record<string, string>; state: RankingState | 'unlinked'; disabled: boolean
  toggle: () => void; reload: () => void; refreshSession: () => void; refreshBinding: () => void
}) {
  if (state === 'unlinked') return <p>{copy.rankingLink}</p>
  if (state === 'loading') return <p role="status">{copy.rankingLoading}</p>
  if (typeof state === 'string') {
    const session = state === 'rankingSessionChanged'
    const binding = state === 'rankingBindingChanged'
    return <>
      <p role="alert">{copy[state]}</p>
      <button type="button" className="secondary-button" disabled={disabled}
        onClick={session ? refreshSession : binding ? refreshBinding : reload}>
        <RefreshCw size={15} aria-hidden="true" />{session ? copy.check : binding ? copy.githubRetry : copy.rankingReload}
      </button>
    </>
  }
  const { participating } = state.value
  const saving = state.phase === 'saving'
  const Icon = participating ? ToggleRight : ToggleLeft
  return <>
    <button type="button" className="ranking-switch" role="switch" aria-checked={participating}
      aria-describedby="ranking-scope" disabled={saving || disabled} onClick={toggle}>
      <Icon aria-hidden="true" size={30} />{copy.rankingLabel}
    </button>
    <p id="ranking-scope">{copy.rankingScope}</p>
    {saving && <p role="status">{copy.rankingSaving}</p>}
    {state.phase === 'saved' && <p role="status">{participating ? copy.rankingJoined : copy.rankingLeft}</p>}
  </>
}

// onIdentity reports the binding so the account page can refresh honors after a link change:
// undefined while the binding is (re)checked or failed to load, null when the server
// confirmed no link, and the identity when the server confirmed one.
export function GitHubAccount({ locale, subject, onIdentity, refreshSession, contributions }: {
  locale: Locale; subject: string; refreshSession: () => void
  contributions: boolean
  onIdentity?: (subject: string, identity: GitHubIdentity | undefined) => void
}) {
  const copy = messages(locale, 'account')
  const [status, setStatus] = useState<GitHubAccountStatus | null>(null)
  const [error, setError] = useState('')
  const [working, setWorking] = useState<'start' | 'unlink' | 'stop' | null>(null)
  const [attempt, setAttempt] = useState(0)
  const channel = useRef<BroadcastChannel | null>(null)
  const editor = useRef<ReturnType<typeof leaderboardEditor> | null>(null)
  const [ranking, setRanking] = useState<RankingState>('loading')
  const githubId = !contributions && working !== 'unlink' ? status?.identity?.githubId : undefined
  const saving = typeof ranking === 'object' && ranking.phase === 'saving'
  const disabled = working !== null || saving

  useEffect(() => {
    if (!githubId) return
    const controller = new AbortController()
    editor.current = leaderboardEditor(subject, githubId, controller.signal, setRanking)
    void editor.current.reload()
    return () => {
      controller.abort()
      editor.current = null
    }
  }, [subject, githubId])

  useEffect(() => {
    const controller = new AbortController()
    void requestGitHubAccount('status', subject, { signal: controller.signal }).then(next => {
      if (!controller.signal.aborted) setStatus(next)
    }).catch(cause => {
      if (!controller.signal.aborted) {
        setError(cause instanceof Error && cause.message === 'reauthentication_required' ? 'githubReauth' : 'githubLoadError')
      }
    })
    return () => controller.abort()
  }, [attempt, subject])

  useEffect(() => {
    onIdentity?.(subject, status ? status.identity : undefined)
  }, [status, subject, onIdentity])

  const refresh = useCallback(() => {
    setStatus(null)
    setRanking('loading')
    setError('')
    setAttempt(previous => previous + 1)
  }, [])

  useEffect(() => {
    try { channel.current = new BroadcastChannel(accountChannelName) } catch { /* Visibility also rechecks the link. */ }
    if (channel.current) channel.current.onmessage = refresh
    const visible = () => { if (document.visibilityState === 'visible') refresh() }
    const restored = (event: PageTransitionEvent) => { if (event.persisted) refresh() }
    document.addEventListener('visibilitychange', visible)
    window.addEventListener('pageshow', restored)
    return () => {
      channel.current?.close()
      channel.current = null
      document.removeEventListener('visibilitychange', visible)
      window.removeEventListener('pageshow', restored)
    }
  }, [refresh])

  async function change(action: 'start' | 'unlink' | 'stop') {
    if (!status || disabled) return
    setWorking(action)
    setError('')
    try {
      if (action === 'start') {
        location.assign(await requestGitHubAccount('start', subject, { locale }))
        return
      }
      await requestGitHubAccount(action, subject)
      refresh()
      channel.current?.postMessage('refresh')
    } catch {
      setError(action === 'start' ? 'githubStartError' : action === 'stop' ? 'githubStopError' : 'githubUnlinkError')
      if (action !== 'start') setStatus(null)
    } finally {
      setWorking(null)
    }
  }

  const pending = !status && (error === 'githubReauth'
    ? <a className="primary-button" href={'/api/auth/nyxid/login?' + new URLSearchParams({ lang: locale })}>{copy.signIn}</a>
    : error
      ? <button className="secondary-button" onClick={refresh}><RefreshCw size={15} /> {copy.githubRetry}</button>
      : <p role="status">{copy.githubChecking}</p>)
  if (contributions) {
    if (status?.identity) return <AccountContributions key={status.identity.githubId}
      githubId={status.identity.githubId} subject={subject} locale={locale} bindingChanged={refresh} />
    return <section className="account-card" aria-labelledby="account-contributions-heading">
      <h2 id="account-contributions-heading" tabIndex={-1}><BookCheck aria-hidden="true" />{copy.contributionsTitle}</h2>
      <div className="account-body">
        {error && <p role="alert">{copy[error]}</p>}
        {pending}
        {status && <>
          <p>{copy.proofNotLinked}</p>
          <a className="secondary-button" href={pageHref(locale, 'account/settings') + '#github-heading'}>{copy.githubTitle}</a>
        </>}
      </div>
    </section>
  }
  const grant = status?.delegation
  const deadline = grant === 'renewable' ? status?.refreshExpiresAt : grant === 'temporary' ? status?.accessExpiresAt : null
  const grantText = {
    none: copy.githubOff, unavailable: copy.githubUnknown, expired: copy.githubExpired,
    temporary: status?.renewRequested ? copy.githubNoRefresh : copy.githubTemporary,
    renewable: copy.githubRenewable,
  }
  return <section className="account-card" aria-labelledby="github-heading">
    <h2 id="github-heading" tabIndex={-1}><Link2 aria-hidden="true" />{copy.githubTitle}</h2>
    <div className="account-body">
      {error && <p role="alert">{copy[error]}</p>}
      {!status ? pending : status.identity ? <>
          <p>{copy.githubLinked}</p>
          <dl className="account-details">
            <dt>{copy.githubLogin}</dt><dd>@{status.identity.login}</dd>
            <dt>{copy.githubId}</dt><dd><code>{status.identity.githubId}</code></dd>
          </dl>
          <p role="status">{grantText[status.delegation]} {deadline && <time dateTime={new Date(deadline * 1000).toISOString()}>
            {new Date(deadline * 1000).toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'short' })}
          </time>}</p>
          <div className="account-links">
            {grant !== 'none' && grant !== 'expired' && <button className="secondary-button" disabled={disabled} aria-busy={working === 'stop'} onClick={() => void change('stop')}><CircleStop size={15} /> {copy.githubStop}</button>}
            <button className="secondary-button" disabled={disabled} aria-busy={working === 'unlink'} onClick={() => void change('unlink')}><Unlink2 size={15} /> {copy.githubUnlink}</button>
          </div>
        </> : <p>{status.enabled ? copy.githubDescription : copy.githubUnavailable}</p>}
      {status?.enabled && <>
        <p id="github-delegation">{copy.githubDelegation}</p>
        <p id="github-renewal">{copy.githubRenewTerms}</p>
        <button className="primary-button" disabled={disabled} aria-busy={working === 'start'} aria-describedby="github-delegation github-renewal" onClick={() => void change('start')}>
          {status.identity ? <RefreshCw size={15} /> : <Link2 size={15} />} {status.identity ? copy.githubRefreshLogin : copy.githubConnect}
        </button>
      </>}
      {status && working !== 'unlink' && <LeaderboardControl copy={copy} state={status.identity ? ranking : 'unlinked'}
        disabled={disabled} toggle={() => void editor.current?.toggle()} reload={() => void editor.current?.reload()}
        refreshSession={refreshSession} refreshBinding={refresh} />}
    </div>
  </section>
}
