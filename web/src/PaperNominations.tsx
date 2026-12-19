import { useEffect, useRef, useState, type FormEvent } from 'react'
import { CheckCircle2, FilePlus2, FileText, Link2, RefreshCw, Search } from 'lucide-react'
import { nominationPrompt } from './agentPrompt'
import { SkillInvocation } from './SkillInvocation'
import { formatEventTime, type Locale } from './locale'
import { paperHref } from './paperRoutes'
import {
  canNominate, findNomination, listNominations, nominationError, prepareNomination, readPending,
  rememberPending, sendNomination, type Nomination, type NominationPage, type NominationView,
} from './paperNominations.ts'
import type en from './messages/en/papers.json'
import './paperNominations.css'

type Copy = typeof en & Record<string, string>
type Props = { locale: Locale; copy: Copy; view: NominationView; subject: string; refreshSession: () => void }

function NominationRow({ item, view, locale, copy }: Pick<Props, 'locale' | 'copy' | 'view'> & { item: Nomination }) {
  const statuses = { nominated: copy.nominationOpen, preparing: copy.nominationPreparing,
    submitted: copy.nominationSubmitted, expired: copy.nominationExpired }
  const label = view === 'claimed' ? copy.nominationResume : copy.nominationClaim
  const actionable = !item.requestId && ((view === 'open' && item.status === 'nominated')
    || (view === 'claimed' && item.status === 'preparing' && !!item.claimId))
  const time = (seconds: number) => {
    const iso = new Date(seconds * 1000).toISOString()
    return <time dateTime={iso}>{formatEventTime(locale, iso)}</time>
  }
  return <li>
    <div className="nomination-source">
      {item.doi ? <Link2 aria-hidden="true" size={18} /> : <FileText aria-hidden="true" size={18} />}
      <h3>{item.doi || (item.size ? 'PDF (' + (item.size / 1048576).toFixed(2) + ' MiB)' : 'PDF')}</h3>
      <span data-state={item.status}>{statuses[item.status]}</span>
    </div>
    {item.sha256 && <small>SHA-256 <code>{item.sha256}</code></small>}
    <div className="nomination-times">
      <span>{copy.nominationCreated} {time(item.createdAt)}</span>
      {item.status === 'preparing' && item.claimUntil && <span>{copy.nominationUntil} {time(item.claimUntil)}</span>}
      {item.status === 'nominated' && <span>{copy.nominationExpires} {time(item.expiresAt)}</span>}
    </div>
    {view === 'mine' && <small>{copy.nominationId} <code>{item.id}</code>
      {item.requestId && <><br />{copy.nominationRequest} <code>{item.requestId}</code></>}</small>}
    {item.status === 'submitted' && item.paperId && <a href={paperHref(locale, { id: item.paperId })}>{copy.nominationRound}</a>}
    {actionable && <details>
      <summary>{label}</summary>
      <p>{copy.nominationSkill}</p>
      <SkillInvocation locale={locale} label={label + ' ' + item.id} prompt={nominationPrompt(item.id)} />
    </details>}
  </li>
}

function NominationForm({ subject, copy, locale, page, reload, accessLost }: Pick<Props, 'subject' | 'copy' | 'locale'> & {
  page?: NominationPage; reload: () => void; accessLost: () => void
}) {
  const [pending, setPending] = useState(() => readPending(subject))
  const [pdf, setPdf] = useState(() => !!pending && 'sha256' in pending)
  const [busy, setBusy] = useState(false)
  const [volatile, setVolatile] = useState(false)
  const [error, setError] = useState('')
  const [receipt, setReceipt] = useState<Nomination>()
  const [retry, setRetry] = useState(false)
  const request = useRef<AbortController | null>(null)
  useEffect(() => () => request.current?.abort(), [])
  const checkOnly = pending && !retry
  const allowed = canNominate(page)

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (request.current || (!pending && !allowed)) return
    const form = event.currentTarget
    const values = new FormData(form)
    const controller = new AbortController()
    const { signal } = controller
    request.current = controller
    setBusy(true)
    setError('')
    setReceipt(undefined)
    const upload = { file: values.get('file') as File | undefined, authorized: values.has('authorized') }
    let original = pending
    let sending = false
    try {
      let result = original && await findNomination(subject, original, signal)
      if (signal.aborted) return
      if (!result) {
        if (checkOnly) {
          setRetry(true)
          return
        }
        if (!original) {
          original = await prepareNomination(pdf ? upload : { doi: String(values.get('doi') ?? '') })
          if (signal.aborted) return
          setVolatile(!rememberPending(subject, original))
          setPending(original)
        }
        sending = true
        result = await sendNomination(subject, original, upload, signal)
        if (signal.aborted) return
      }
      rememberPending(subject)
      setPending(undefined)
      setRetry(false)
      setReceipt(result)
      form.reset()
      reload()
    } catch (err) {
      if (signal.aborted) return
      const key = nominationError(err)
      if (key === 'nominationAccess') { accessLost(); return }
      if (sending && ['nominationInvalid', 'nomination_limit', 'nomination_conflict',
        'paper_participation_restricted', 'nominationBusy', 'nominationSize'].includes(key)) {
        rememberPending(subject)
        setPending(undefined)
        setRetry(false)
        reload()
      }
      setError(original && key === 'unavailable' ? copy.nominationUnknown : copy[key])
    } finally {
      request.current = null
      if (!signal.aborted) setBusy(false)
    }
  }

  return <section className="nomination-form" aria-labelledby="nominate-paper">
    <h2 id="nominate-paper">{copy.nominationNew}</h2>
    {page && <div className="nomination-balance">
      <span>{copy.nominationAvailable} <strong>{page.available}</strong></span>
      <span>{copy.nominationActive} <strong>{page.active} / 3</strong></span>
    </div>}
    <p id="nomination-rules">{copy.nominationRules}</p>
    {page && !allowed && !pending && <p role="status">{copy.nomination_limit}</p>}
    <form onSubmit={submit} aria-describedby="nomination-rules" aria-busy={busy}>
      <fieldset disabled={busy}>
        {pending ? <div className="nomination-pending">
          <strong>{copy.nominationPending}</strong>
          <small>{copy.nominationRequest} <code>{pending.requestId}</code></small>
          <small>{'doi' in pending ? pending.doi : 'SHA-256 ' + pending.sha256}</small>
          {volatile && <p>{copy.nominationSession}</p>}
          {retry && <p role="status">{copy.nominationReplay}</p>}
        </div> : <div role="group" aria-label={copy.nominationSource} className="nomination-mode">
          <button type="button" aria-pressed={!pdf} onClick={() => { setPdf(false); setError('') }}><Link2 aria-hidden="true" size={16} /> DOI</button>
          <button type="button" aria-pressed={pdf} onClick={() => { setPdf(true); setError('') }}><FileText aria-hidden="true" size={16} /> PDF</button>
        </div>}
        {pdf ? <div hidden={!!checkOnly}>
          <label>{copy.nominationChoose}
            <input name="file" type="file" accept="application/pdf,.pdf" required={!checkOnly} />
          </label>
          <label className="nomination-consent">
            <input type="checkbox" name="authorized" required={!checkOnly} />{copy.nominationAuthorization}
          </label>
        </div> : !pending && <label>{copy.nominationIdentifier}
          <input name="doi" type="text" required autoCapitalize="none" spellCheck={false} placeholder="10.1000/182" />
        </label>}
        <button type="submit" className="primary-button" disabled={!pending && !allowed}>
          {checkOnly ? <Search size={17} aria-hidden="true" /> : <FilePlus2 size={17} aria-hidden="true" />}
          {checkOnly ? copy.nominationCheck : pending ? copy.nominationRetry : copy.nominationSend}
        </button>
      </fieldset>
      {busy && <p role="status">{copy.nominationWorking}</p>}
      {error && <p role="alert">{error}</p>}
      {receipt && <div role="status" className="nomination-receipt">
        <strong><CheckCircle2 size={17} aria-hidden="true" /> {copy.nominationConfirmed}</strong>
        <small>{copy.nominationId} <code>{receipt.id}</code></small>
        <small>{copy.nominationRequest} <code>{receipt.requestId}</code></small>
        <a href={paperHref(locale, { nominations: 'mine' })}>{copy.nominationMine}</a>
      </div>}
    </form>
  </section>
}

export default function PaperNominations({ subject, locale, view, copy, refreshSession }: Props) {
  const [page, setPage] = useState<NominationPage>()
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(true)
  const [query, setQuery] = useState<{ view: NominationView; before?: string }>({ view })
  const [lost, setLost] = useState(false)
  const labels = { open: copy.nominationCommunity, mine: copy.nominationMine, claimed: copy.nominationClaimed }
  const empty = { open: copy.nominationEmpty, mine: copy.nominationEmptyMine, claimed: copy.nominationEmptyClaimed }
  // History navigation can switch lists without a click. Never reuse a cursor
  // or display an actionable row from the previous list.
  if (query.view !== view) {
    setQuery({ view })
    setPage(undefined)
    setError('')
  }
  useEffect(() => {
    if (lost) return
    const controller = new AbortController()
    const { signal } = controller
    setLoading(true)
    setError('')
    if (!query.before) setPage(undefined)
    listNominations(subject, view, query.before, signal).then(next => {
      if (!signal.aborted) setPage(previous => !query.before || !previous ? next :
        { ...next, items: [...previous.items, ...next.items] })
    }).catch(err => {
      if (signal.aborted) return
      const key = nominationError(err)
      if (key === 'nominationAccess') { setPage(undefined); setLost(true) }
      else setError(copy[key])
    }).finally(() => { if (!signal.aborted) setLoading(false) })
    return () => controller.abort()
  }, [subject, view, query, copy, lost])
  if (lost) return <div role="alert">{copy.nominationAccess}{' '}
    <button type="button" className="secondary-button" onClick={() => { refreshSession(); setQuery({ view }); setLost(false) }}>{copy.retry}</button></div>
  return <div className="paper-nominations">
    <NominationForm subject={subject} locale={locale} copy={copy} page={page}
      reload={() => setQuery({ view })} accessLost={() => { setPage(undefined); setLost(true) }} />
    <section className="nomination-directory" aria-label={labels[view]}>
      <nav aria-label={copy.nominations}>
        {(['open', 'mine', 'claimed'] as const).map(value =>
          <a key={value} href={paperHref(locale, { nominations: value })}
            aria-current={view === value ? 'page' : undefined}>{labels[value]}</a>)}
        <button title={copy.refresh} aria-label={copy.refresh} type="button" disabled={loading} onClick={() => setQuery({ view })}>
          <RefreshCw aria-hidden="true" size={17} />
        </button>
      </nav>
      {view !== 'mine' && <p>{copy.nominationClaimRules}</p>}
      {page && !page.items.length && <p role="status">{empty[view]}</p>}
      {page && <ul>{page.items.map(item => <NominationRow key={item.id} item={item} view={view} locale={locale} copy={copy} />)}</ul>}
      {loading && <p role="status">{copy.loading}</p>}
      {error ? <p role="alert">{error} <button type="button" className="secondary-button"
        onClick={() => setQuery({ ...query })}>{copy.retry}</button></p>
        : page?.nextCursor && <button className="secondary-button" disabled={loading}
          onClick={() => setQuery({ view, before: page.nextCursor! })}>{copy.more}</button>}
    </section>
  </div>
}
