import { useEffect, useRef, useState } from 'react'
import { ArrowUpRight, BadgeCheck, IdCard, RefreshCw } from 'lucide-react'
import { orcidAccountView, readOrcidAccount } from './account'
import type { Locale } from './locale'
import { messages } from './messages'

type Result = Awaited<ReturnType<typeof readOrcidAccount>> | 'sessionChanged' | 'error'

export function OrcidAccount({ locale, subject, refreshSession }: {
  locale: Locale; subject: string; refreshSession: () => void
}) {
  const copy = messages(locale, 'account')
  const [marker] = useState(() => new URLSearchParams(location.search).get('orcid'))
  const [result, setResult] = useState<Result | null>(null)
  const [attempt, setAttempt] = useState(0)
  const heading = useRef<HTMLHeadingElement>(null)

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
      const changed = cause instanceof Error && (cause.message === 'signedOut' || cause.message === 'accountChanged')
      setResult(changed ? 'sessionChanged' : 'error')
    })
    return () => controller.abort()
  }, [subject, attempt])

  function retry() {
    if (result === 'sessionChanged') return refreshSession()
    setResult(null)
    setAttempt(value => value + 1)
  }

  const view = result && typeof result === 'object' ? orcidAccountView(result, locale, marker) : null
  return <section className="account-card" aria-labelledby="orcid-heading">
    <h2 id="orcid-heading" ref={heading} tabIndex={-1}><IdCard aria-hidden="true" />ORCID iD</h2>
    <div className="account-body">
      {!result && <p role="status">{copy.orcidChecking}</p>}
      {typeof result === 'string' && <>
        <p role="alert">{result === 'sessionChanged' ? copy.orcidSessionChanged : copy.orcidLoadError}</p>
        <button type="button" className="secondary-button" onClick={retry}>
          <RefreshCw size={15} aria-hidden="true" />{result === 'sessionChanged' ? copy.check : copy.contributionsRetry}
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
}
