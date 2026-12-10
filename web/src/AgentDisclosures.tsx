import { useEffect, useRef, useState, type FormEvent } from 'react'
import { requestDisclosure, type DisclosureReceipt } from './account'

const areas = ['proof', 'problem', 'paper', 'paper-review', 'paper-correction', 'discussion', 'github', 'governance', 'other']
const emptyAgent = () => ({ tool: '', model: '', role: '' })
const newDraft = () => ({ id: crypto.randomUUID() as string, revision: 0, area: 'proof', reference: '', agents: [emptyAgent()] })
const uuidPattern = '[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}'

export function AgentDisclosures({ subject, copy, checking }: { subject: string; copy: Record<string, string>; checking: boolean }) {
  const [draft, setDraft] = useState<DisclosureReceipt>(newDraft)
  const [lookup, setLookup] = useState('')
  const [busy, setBusy] = useState(false)
  const [feedback, setFeedback] = useState('')
  const [error, setError] = useState('')
  const pending = useRef<AbortController | null>(null)
  useEffect(() => () => pending.current?.abort(), [])

  async function submit(event: FormEvent, save: boolean) {
    event.preventDefault()
    if (pending.current) return
    const controller = new AbortController()
    pending.current = controller
    setBusy(true)
    setFeedback('')
    setError('')
    const id = save ? draft.id : lookup.trim().toLowerCase()
    if (save) setLookup(id)
    try {
      const input = save ? { area: draft.area, reference: draft.reference.trim(), expectedRevision: draft.revision,
        agents: draft.agents.map(agent => ({ tool: agent.tool.trim(), model: agent.model.trim(), role: agent.role.trim() })) } : undefined
      const receipt = await requestDisclosure(id, subject, input, controller.signal)
      if (!controller.signal.aborted) {
        setDraft(receipt)
        setFeedback(save ? 'disclosureSaved' : 'disclosureLoaded')
      }
    } catch (cause) {
      if (!controller.signal.aborted) {
        const code = cause instanceof Error ? cause.message : ''
        if (code === 'agent_disclosure_changed' || code === '409') setError('disclosureConflict')
        else if (code === 'not_found' || code === '404') setError('disclosureMissing')
        else if (code === 'invalid_agent_disclosure') setError('disclosureInvalid')
        else setError(save ? 'disclosureSaveError' : 'disclosureLoadError')
      }
    } finally {
      pending.current = null
      if (!controller.signal.aborted) setBusy(false)
    }
  }

  if (checking) return null
  return <section id="agent-disclosures" className="agent-disclosures" aria-labelledby="agent-disclosures-heading">
    <h2 id="agent-disclosures-heading">{copy.disclosureTitle}</h2>
    <p>{copy.disclosureIntro}</p>
    <p>{copy.disclosurePolicy}</p>
    <form onSubmit={event => void submit(event, false)}>
      <label>{copy.disclosureLookup}<input required pattern={uuidPattern} value={lookup} spellCheck={false}
        onChange={e => setLookup(e.target.value.trim().toLowerCase())} disabled={busy} /></label>
      <button className="secondary-button" disabled={busy}>{copy.disclosureRead}</button>
    </form>
    <form onSubmit={event => void submit(event, true)}>
      <fieldset disabled={busy}>
        <legend>{draft.revision ? copy.disclosureEdit : copy.disclosureCreate}</legend>
        <label>{copy.disclosureArea}<select value={draft.area} onChange={e => setDraft({ ...draft, area: e.target.value })}>
          {(areas.includes(draft.area) ? areas : [...areas, draft.area]).map(area =>
            <option key={area} value={area}>{copy['disclosureArea-' + area] ?? area}</option>)}
        </select></label>
        <label>{copy.disclosureReference}<input required value={draft.reference} placeholder={copy.disclosureReferenceHint}
          onChange={e => setDraft({ ...draft, reference: e.target.value })} /></label>
        {draft.agents.map((agent, index) => <fieldset key={index}>
          <legend>{copy.disclosureAgent.replace('{n}', String(index + 1))}</legend>
          {(['tool', 'model', 'role'] as const).map(field => <label key={field}>{copy['disclosureField-' + field]}
            <input required value={agent[field]} placeholder={copy['disclosureHint-' + field]}
              onChange={e => setDraft({ ...draft, agents: draft.agents.map((row, i) =>
                i === index ? { ...row, [field]: e.target.value } : row) })} />
          </label>)}
          {draft.agents.length > 1 && <button className="secondary-button" type="button"
            onClick={() => setDraft({ ...draft, agents: draft.agents.filter((_, i) => i !== index) })}>{copy.disclosureRemove}</button>}
        </fieldset>)}
        <div className="account-links">
          {draft.agents.length < 32 && <button type="button" className="secondary-button"
            onClick={() => setDraft({ ...draft, agents: [...draft.agents, emptyAgent()] })}>{copy.disclosureAdd}</button>}
          <button className="primary-button">{copy.disclosureSave}</button>
        </div>
      </fieldset>
    </form>
    {busy && <p role="status">{copy.disclosureBusy}</p>}
    {error && <p role="alert">{copy[error]}</p>}
    {draft.revision > 0 && <div>
      <p role="status">{feedback && copy[feedback]} {copy.disclosureReceipt} <code>{draft.id}</code> · {copy.disclosureRevision} {draft.revision}</p>
      <p>{copy.disclosureKeep}</p>
      <button className="secondary-button" disabled={busy} onClick={() => {
        setDraft(newDraft())
        setLookup('')
        setError('')
        setFeedback('')
      }}>{copy.disclosureNew}</button>
    </div>}
  </section>
}
