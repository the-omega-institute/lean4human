import { useEffect, useState } from 'react'
import { ArrowUpRight, FileText, Save, Globe, Lock, UserCheck, UserMinus } from 'lucide-react'
import { z } from 'zod'
import { expectedSubjectHeader } from './account'
import { messages } from './messages'
import { contributorHref, pageHref, type Locale } from './locale'
import { MathText } from './MathText'
import { noteDraft, problemHref, type ProblemDetail } from './problems'
import { SkillInvocation } from './SkillInvocation'

const noteSchema = z.object({
  invited: z.array(z.string()), authors: z.array(z.string()),
  title: z.string(), text: z.string(), revision: z.string(),
  shared: z.boolean(), reservedDoi: z.string().optional(),
})
const viewSchema = z.object({ solver: z.boolean(), canCredit: z.boolean(), credited: z.boolean(), note: noteSchema.nullable() })
type View = z.infer<typeof viewSchema>
type Draft = NonNullable<ReturnType<typeof noteDraft>>
const listing = noteSchema.pick({ title: true }).extend({ problemId: z.string(), proofSha: z.string() })

export function ProfileNotes({ id, locale }: { id: string; locale: Locale }) {
  const t = messages(locale, 'problems')
  const [items, setItems] = useState<z.infer<typeof listing>[]>([])
  const [cursor, setCursor] = useState('')
  const [more, setMore] = useState(false)
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    const request = new AbortController()
    const path = '/api/v1/contributors/' + encodeURIComponent(id) + '/notes'
    void fetch(path + (cursor ? '?after=' + encodeURIComponent(cursor) : ''), {
      signal: request.signal, credentials: 'omit', cache: 'no-store',
    }).then(async response => {
      if (!response.ok) throw Error()
      const next = listing.array().parse(await response.json())
      if (request.signal.aborted) return
      setItems(previous => cursor ? [...previous, ...next] : next)
      setMore(next.length === 20)
    }).catch(() => { if (!request.signal.aborted) setFailed(true) })
    return () => request.abort()
  }, [id, cursor])
  if (!items.length && !failed) return null
  return <section>
    <h2 className="contributor-works-heading">{t.notePapers}</h2>
    {items.map(item => <p key={item.problemId}>
      <a className="catalog-text-link" href={problemHref(locale, item.problemId) + '#resolution-note'}>
        <FileText size={16} aria-hidden="true" />{item.title}
      </a>
    </p>)}
    {failed && <p role="alert">{t.noteError}</p>}
    {more && <button type="button" className="secondary-button" onClick={() => {
      setMore(false)
      setCursor(items[items.length - 1].problemId)
    }}>{t.noteMore}</button>}
  </section>
}

export function ResolutionNote({ problem, locale, subject }: {
  problem: ProblemDetail; locale: Locale; subject?: string
}) {
  const draft = noteDraft(problem, messages(locale, 'problems'))
  if (!draft) return null
  return <Manuscript draft={draft} locale={locale} subject={subject} proofSha={problem.inscription!.proofSha} />
}

function Manuscript({ draft, locale, subject, proofSha }: {
  draft: Draft; locale: Locale; subject?: string; proofSha: string
}) {
  const t = messages(locale, 'problems')
  const [view, setView] = useState<View>()
  const [title, setTitle] = useState(draft.title)
  const [text, setText] = useState(draft.text)
  const [doi, setDoi] = useState('')
  const [invited, setInvited] = useState('')
  const [confirm, setConfirm] = useState(false)
  const [phase, setPhase] = useState<'loading' | 'ok' | 'saving' | 'saved' | 'error'>('loading')
  const { evidence } = draft
  const path = '/api/v1/problems/' + encodeURIComponent(evidence.problemId)
  useEffect(() => {
    const request = new AbortController()
    void fetch(path + '/note', {
      signal: request.signal, credentials: subject ? 'same-origin' : 'omit', cache: 'no-store',
      headers: subject ? expectedSubjectHeader(subject) : {},
    }).then(async response => {
      if (!response.ok) throw Error()
      const next = viewSchema.parse(await response.json())
      if (request.signal.aborted) return
      setView(next)
      if (next.note) {
        setTitle(next.note.title)
        setText(next.note.text)
        setDoi(next.note.reservedDoi ?? '')
        setInvited(next.note.invited.join(', '))
      }
      setPhase('ok')
    }).catch(() => { if (!request.signal.aborted) setPhase('error') })
    return () => request.abort()
  }, [path, subject])
  const busy = phase === 'saving'
  const changed = () => { setConfirm(false); setPhase('ok') }
  async function save(shared: boolean, credit = false) {
    if (!subject || !view || busy || (credit ? !view.canCredit : !view.solver || (shared && !confirm))) return
    setPhase('saving')
    try {
      const response = await fetch(path + (credit ? '/note/credit' : '/note'), {
        method: 'PUT', credentials: 'same-origin',
        headers: { ...expectedSubjectHeader(subject), 'Content-Type': 'application/json' },
        body: JSON.stringify(credit ? { revision: view.note?.revision, accept: !view.credited }
          : { proofSha, digest: evidence.digest, revision: view.note?.revision, invited: invited.split(/[,，\s]+/).filter(Boolean),
          title, text, shared, reservedDoi: doi || undefined }),
      })
      if (!response.ok) throw Error()
      setView(viewSchema.parse(await response.json()))
      setConfirm(false)
      setPhase('saved')
    } catch { setPhase('error') }
  }
  const invocation = (reserve: boolean) => <SkillInvocation locale={locale}
    label={reserve ? t.noteReserve : t.noteWrite} skillLabel={t.noteSkill} prompt={{
      skill: 'lean4human-resolution-note', goal: reserve ? t.noteReserveGoal : t.noteWriteGoal,
      details: JSON.stringify({ mode: reserve ? 'reserve' : 'write', problem: new URL(path, location.origin).href,
        ...evidence, acknowledgement: t.noteAcknowledgement, ...(reserve && { title, reservedDoi: doi || undefined }) }),
    }} />
  return <section className="resolution-note" id="resolution-note">
    <h2><FileText size={18} aria-hidden="true" />{t.noteHeading}</h2>
    {phase === 'error' && <p role="alert">{t.noteError}</p>}
    {view?.note?.shared && <article>
      <h3>{view.note.title}</h3>
      <p>{t.noteAuthors} · {view.note.authors.map(id => <a key={id} href={contributorHref(locale, id)}>#{id} </a>)}</p>
      <MathText text={view.note.text} wrap />
      <a className="catalog-text-link" href={evidence.proof}>{t.noteEvidence}<ArrowUpRight size={14} aria-hidden="true" /></a>
    </article>}
    {view?.canCredit && <button type="button" className="secondary-button" disabled={busy} onClick={() => void save(false, true)}>
      {view.credited ? <UserMinus size={16} /> : <UserCheck size={16} />}{view.credited ? t.noteUnlist : t.noteCredit}
    </button>}
    {view?.solver && <details open={!view.note?.shared}>
      <summary>{t.noteWrite}</summary>
      {invocation(false)}
      <fieldset disabled={busy} onChange={changed}>
        <label>{t.noteTitle}<input value={title} onChange={e => setTitle(e.target.value)} /></label>
        <label>{t.noteText}<textarea rows={11} value={text} onChange={e => setText(e.target.value)} /></label>
        <label>{t.noteInvite}<input value={invited} onChange={e => setInvited(e.target.value)} /></label>
        <details>
          <summary>{t.noteReserve}</summary>
          <p>{t.notePrivateDoi}</p>
          {invocation(true)}
          <div className="problem-actions">
            <a href="https://zenodo.org/me/uploads" target="_blank" rel="noreferrer">{t.noteDrafts}</a>
            {!doi && <a href="https://zenodo.org/uploads/new" target="_blank" rel="noreferrer">{t.noteDeposit}</a>}
            <a href="https://help.zenodo.org/docs/deposit/describe-records/reserve-doi/" target="_blank" rel="noreferrer">{t.noteHelp}</a>
          </div>
          <label>{t.noteDoi}<input value={doi} placeholder="10.5281/zenodo.…" onChange={e => setDoi(e.target.value)} /></label>
        </details>
      </fieldset>
      <label><input type="checkbox" checked={confirm} onChange={e => setConfirm(e.target.checked)} /> {t.noteConfirm}</label>
      <div className="problem-actions">
        <button className="secondary-button" disabled={busy} onClick={() => void save(false)}>
          {view.note?.shared ? <Lock size={16} /> : <Save size={16} />}{view.note?.shared ? t.noteHide : t.noteSave}
        </button>
        <button className="primary-button" disabled={!confirm || busy} onClick={() => void save(true)}>
          <Globe size={16} />{view.note?.shared ? t.noteSavePublic : t.noteShare}
        </button>
        <span role="status">{phase === 'saved' && t.noteSaved + ' · '}{view.note?.shared ? t.notePublic : t.notePrivate}</span>
      </div>
    </details>}
    {view && !view.solver && !view.note && <>
      <p>{t.noteAuthor} · GitHub #{evidence.solver}</p>
      {!subject && <a className="catalog-text-link" href={pageHref(locale, 'account')}>{t.noteSignedOut}</a>}
    </>}
  </section>
}
