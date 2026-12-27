import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from 'react'
import { readDisclosure, type DisclosureReceipt } from './account'

const uuidPattern = '[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}'

export function AgentDisclosures({ subject, copy, checking, targeted, locale }: {
  subject: string; copy: Record<string, string>; checking: boolean; targeted: boolean; locale: string
}) {
  const [lookup, setLookup] = useState('')
  const [receipt, setReceipt] = useState<DisclosureReceipt | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const pending = useRef<AbortController | null>(null)
  useEffect(() => () => pending.current?.abort(), [])
  const summary = useRef<HTMLElement>(null)
  const focused = useRef('')
  useLayoutEffect(() => {
    if (!targeted) { focused.current = ''; return }
    if (checking || focused.current === locale || !summary.current) return
    focused.current = locale
    summary.current.closest('details')!.open = true
    if (document.activeElement?.matches('main :is(input, textarea, select, button, a)')) return
    summary.current.focus({ preventScroll: true })
    summary.current.scrollIntoView({ block: 'start' })
  }, [checking, targeted, locale])

  async function read(event: FormEvent) {
    event.preventDefault()
    if (pending.current) return
    const controller = new AbortController()
    pending.current = controller
    setBusy(true)
    setReceipt(null)
    setError('')
    try {
      const record = await readDisclosure(lookup, subject, controller.signal)
      if (!controller.signal.aborted) setReceipt(record)
    } catch (cause) {
      if (!controller.signal.aborted) {
        const code = cause instanceof Error ? cause.message : ''
        setError(code === 'not_found' || code === '404' ? 'disclosureMissing' : 'disclosureLoadError')
      }
    } finally {
      pending.current = null
      if (!controller.signal.aborted) setBusy(false)
    }
  }

  if (checking) return null
  return <details id="agent-disclosures" className="agent-disclosures" open={targeted || undefined}>
    <summary ref={summary}>{copy.disclosureTitle}</summary>
    <p>{copy.disclosureIntro}</p>
    <form onSubmit={read}>
      <label>{copy.disclosureLookup}<input required pattern={uuidPattern} value={lookup} spellCheck={false}
        onChange={e => { setLookup(e.target.value.trim().toLowerCase()); setReceipt(null); setError('') }} disabled={busy} /></label>
      <button className="secondary-button" disabled={busy}>{copy.disclosureRead}</button>
    </form>
    {busy && <p role="status">{copy.disclosureBusy}</p>}
    {error && <p role="alert">{copy[error]}</p>}
    {receipt && <div>
      <p role="status">{copy.disclosureReceipt} <code>{receipt.id}</code> · {copy.disclosureRevision} {receipt.revision}</p>
      <dl className="account-details">
        <dt>{copy.disclosureArea}</dt><dd>{copy['disclosureArea-' + receipt.area] ?? receipt.area}</dd>
        <dt>{copy.disclosureReference}</dt><dd>{receipt.reference}</dd>
      </dl>
      <ul>{receipt.agents.map((agent, index) => <li key={index}>
        <bdi>{agent.tool}</bdi> · <bdi>{agent.model}</bdi> · {agent.role}
      </li>)}</ul>
    </div>}
  </details>
}
