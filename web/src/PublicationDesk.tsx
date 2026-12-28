import { useEffect, useRef, useState } from 'react'
import { ArrowLeft, ArrowRight, RefreshCw } from 'lucide-react'
import { formatEventTime, pageHref, type Locale } from './locale'
import { messages } from './messages'
import enPapers from './messages/en/papers.json'
import zhPapers from './messages/zh/papers.json'
import { PaperPdf } from './PaperPdf'
import { archiveProgress, paperRecord, problemHref, reviewStates } from './problems'
import {
  authorizationDigest, decidePublication, mayApprove, publicationActions, publicationDetail, publicationOriginals, publicationQueue, releaseLinks,
  topicPullRequest, type Originals, type Publication, type PublicationAction, type PublicationPage, type SavedPublication,
} from './publicationReview'
import './paperReading.css'

export type ReviewDraft = Pick<Publication, 'id' | 'commit' | 'revision'> & { subject: string; note: string; pull: string }
export type DraftProps = { draft?: ReviewDraft; onDraft: (value?: ReviewDraft) => void }
type Props = DraftProps & { locale: Locale; subject: string; query: URLSearchParams; onAccessError: (code: string) => void }
type EditionProps = Props & { review: Publication; onChange: (value: SavedPublication) => void; onError: (code: string) => void }

function deskHref(locale: Locale, query: URLSearchParams, id?: string, cursor = query.get('before')) {
  const params = new URLSearchParams({ view: 'publication' })
  for (const field of ['status', 'edition', 'problem']) {
    const value = query.get(field)
    if (value) params.set(field, value)
  }
  if (cursor) params.set('before', cursor)
  if (id) params.set('review', id)
  return pageHref(locale, 'admin/papers') + '?' + params
}

function errorCode(error: unknown, fallback = 'deskUnavailable') {
  if (error instanceof Error && ['signedOut', 'denied', 'accountChanged', 'stale', 'incomplete', 'invalidPull'].includes(error.message))
    return error.message
  return fallback
}

function time(locale: Locale, at: number) {
  return formatEventTime(locale, new Date(at).toISOString())
}

export function PublicationDesk({ locale, subject, query, onAccessError, draft, onDraft }: Props) {
  const copy = messages(locale, 'adminPapers')
  const [data, setData] = useState<PublicationPage | Publication>()
  const [error, setError] = useState('')
  const [attempt, setAttempt] = useState(0)
  const [receipt, setReceipt] = useState('')
  const id = query.get('review')
  const search = query.toString()
  useEffect(() => {
    const controller = new AbortController()
    const read = id ? publicationDetail(subject, id, controller.signal)
      : publicationQueue(subject, new URLSearchParams(search), controller.signal)
    void read.then(value => {
      if (!controller.signal.aborted) setData(value)
    }, reason => {
      if (!controller.signal.aborted) setError(errorCode(reason))
    })
    return () => controller.abort()
  }, [subject, id, search, attempt])
  useEffect(() => {
    if (['signedOut', 'denied', 'accountChanged'].includes(error)) onAccessError(error)
  }, [error, onAccessError])
  function reload() {
    setReceipt('')
    setData(undefined)
    setError('')
    setAttempt(n => n + 1)
  }
  return <section className="publication-desk">
    <header className="admin-panel-heading">
      <a href={id ? deskHref(locale, query) : pageHref(locale, 'admin/papers')}>
        <ArrowLeft size={15} aria-hidden="true" /> {id ? copy.deskQueue : copy.title}
      </a>
      <button className="secondary-button" type="button" disabled={!error && !data} onClick={reload}>
        <RefreshCw size={14} aria-hidden="true" />{copy.refresh}
      </button>
    </header>
    <h2>{copy.deskTitle}</h2>
    {!id && <QueueFilters locale={locale} query={query} />}
    {error ? <p role="alert">{copy[error]}</p>
      : !data ? <p role="status">{copy.loading}</p>
      : 'items' in data ? <Queue locale={locale} query={query} page={data} />
      : <>
        {receipt && <p role="status">{copy.deskSaved} · {receipt}</p>}
        <PublicationEdition key={data.id + ':' + data.revision} review={data} subject={subject} query={query} locale={locale}
          draft={draft} onDraft={onDraft}
          onAccessError={onAccessError} onError={setError} onChange={updated => {
            onDraft()
            const { receipt } = updated
            setReceipt([copy['desk_' + receipt.action], time(locale, receipt.at), receipt.requestId].join(' · '))
            setData(updated)
          }} />
      </>}
  </section>
}

function QueueFilters({ locale, query }: Pick<Props, 'locale' | 'query'>) {
  const t = messages(locale, 'adminPapers')
  const labels = messages(locale, 'account')
  return <form className="publication-filters" method="get" action={pageHref(locale, 'admin/papers')}>
    <input type="hidden" name="view" value="publication" />
    <label>{t.deskProblem}<input type="search" name="problem" defaultValue={query.get('problem') ?? ''} maxLength={100} /></label>
    <label>{t.deskStage}<select name="status" defaultValue={query.get('status') ?? ''}>
      <option value="">{t.deskAll}</option>
      {reviewStates.map(value => <option key={value} value={value}>{labels['zenodo-' + value]}</option>)}
    </select></label>
    <label>{t.deskEdition}<select name="edition" defaultValue={query.get('edition') ?? ''}>
      <option value="">{t.deskAll}</option>
      <option value="first">{t.deskFirst}</option><option value="revision">{t.deskRevision}</option>
    </select></label>
    <button className="secondary-button">{t.deskFilter}</button>
  </form>
}

function Queue({ locale, query, page }: Pick<Props, 'locale' | 'query'> & { page: PublicationPage }) {
  const t = messages(locale, 'adminPapers')
  const labels = messages(locale, 'account')
  return <>
    {!page.items.length && <p role="status">{t.deskEmpty}</p>}
    <ol className="admin-round-list">{page.items.map(row => {
      const issue = archiveProgress(row.status, row.executionStatus)
      return <li key={row.id}>
        <a className="publication-row" href={deskHref(locale, query, row.id)}>
          <span>
            <strong><bdi>{row.title}</bdi></strong>
            <span className="admin-round-meta">{row.problem} · <code>{row.commit.slice(0, 12)}</code></span>
          </span>
          <span>
            {labels['zenodo-' + row.status]} · {row.previous || row.version > 1 ? t.deskRevision : t.deskFirst}
            {issue && <span className="admin-round-meta">{labels['archive-' + issue]}</span>}
            <span className="admin-round-meta">{time(locale, row.updatedAt)}</span>
          </span>
          <ArrowRight size={16} aria-hidden="true" />
        </a>
      </li>
    })}</ol>
    <nav className="admin-page-links" aria-label={t.deskQueue}>
      {query.get('before') && <a href={deskHref(locale, query, undefined, null)}>{t.firstPage}</a>}
      {page.nextCursor && <a href={deskHref(locale, query, undefined, page.nextCursor)}>{t.nextPage}</a>}
    </nav>
  </>
}

export function PublicationEdition(props: EditionProps) {
  const { subject, review, locale, onAccessError, onError } = props
  const t = messages(locale, 'adminPapers')
  const labels = messages(locale, 'account')
  const [files, setFiles] = useState<Originals>()
  const [preview, setPreview] = useState<File>()
  const [failed, setFailed] = useState(false)
  const [page, setPage] = useState(1)
  const links = releaseLinks(review)
  const issue = archiveProgress(review.status, review.executionStatus)
  const action = publicationActions(review)
  const archived = paperRecord(review.repository.startsWith('lean4human-staging/') ? 'https://sandbox.zenodo.org' : 'https://zenodo.org',
    review.doi, review.status)
  const current = !['superseded', 'revoked', 'rejected', 'verified'].includes(review.status)
  useEffect(() => {
    if (!current) return
    const controller = new AbortController()
    void publicationOriginals(subject, review, locale, controller.signal).then(value => {
      if (!controller.signal.aborted) setFiles(value)
    }, error => {
      if (controller.signal.aborted) return
      const code = errorCode(error)
      if (['signedOut', 'denied', 'accountChanged'].includes(code)) onAccessError(code)
      else if (code === 'stale') onError(code)
      else setFailed(true)
    })
    return () => controller.abort()
  }, [subject, review, locale, onAccessError, onError, current])
  return <article>
    <header className="publication-heading">
      <div className="admin-round-meta">
        <strong>{labels['zenodo-' + review.status]}</strong> {review.previous || review.version > 1 ? t.deskRevision : t.deskFirst} · {time(locale, review.updatedAt)}
        {archived && <a href={archived.url} rel="noreferrer">{archived.publisher} · {archived.doi}</a>}
      </div>
      <h3><bdi>{review.title}</bdi></h3>
      <div className="publication-links">
        <a href={problemHref(locale, review.problem)} target="_blank" rel="noreferrer">{review.problem}</a>
        <a href={links.release} target="_blank" rel="noreferrer"><code>{review.commit}</code></a>
      </div>
      {review.reason && <p className="publication-reason"><bdi>{review.reason}</bdi></p>}
      {issue && <p className="publication-reason">{labels['archive-' + issue]}</p>}
    </header>
    <div className="publication-columns">
      <section>
        <div className="publication-links">
          <a href={links.pdf} target="_blank" rel="noreferrer">{t.deskPdf}</a>
          <a href={links.tex} target="_blank" rel="noreferrer">paper/note.tex</a>
          <a href={links.source} rel="noreferrer">source.zip</a>
        </div>
        <Revision {...props} />
        {current && (failed ? <p role="alert">{t.deskMismatch}</p>
          : !files ? <p role="status">{t.loading}</p> : <>
            <PaperPdf file={files.pdf} copy={locale === 'zh' ? zhPapers : enPapers} page={page}
              changePage={setPage} positions={[]} active="" numbers={new Map()} select={() => {}}
              onPreview={setPreview} onPreviewInvalidated={setPreview} />
            <details><summary>{t.deskTex}</summary>
              <pre className="publication-source" tabIndex={0}>{files.tex}</pre>
            </details>
            <details><summary>{t.deskSources}</summary>
              <p>{files.problem.statement}</p>
              {files.problem.assumptions && <p>{files.problem.assumptions}</p>}
              <pre className="publication-source" tabIndex={0}>{files.problem.leanStatement}</pre>
              {files.problem.source && <p>{files.problem.source}</p>}
              <ol>{files.problem.references.map((ref, index) => <li key={index}>
                <bdi>{ref.citation}</bdi> {ref.locator}
                {ref.url && /^https?:\/\//.test(ref.url) && <> · <a href={ref.url} target="_blank" rel="noreferrer">{ref.url}</a></>}
              </li>)}</ol>
            </details>
          </>)}
        <Evidence {...props} files={files} />
      </section>
      <aside>
        <Decision {...props} files={files} preview={preview} />
        {action.length === 0 && review.status === 'claimed' && <p>{t.deskBusy}</p>}
        <h4>{t.deskHistory}</h4>
        {!review.history.length && <p>{t.deskNoHistory}</p>}
        <ol className="publication-history">{review.history.map((event, index) => {
          const pr = topicPullRequest(review, event.pullRequest)
          return <li key={index}>
            <strong>{t['desk_' + event.action] ?? event.action}</strong> · {time(locale, event.at)}
            <div><bdi>{event.actor ?? t.unknown}</bdi> · r{event.revision}</div>
            {event.reason && <p><bdi>{event.reason}</bdi></p>}
            {event.evidence && <p><bdi>{event.evidence}</bdi></p>}
            {pr && <a href={pr} target="_blank" rel="noreferrer">{t.deskPr}</a>}
          </li>
        })}</ol>
      </aside>
    </div>
  </article>
}

function Revision({ locale, query, review }: EditionProps) {
  const t = messages(locale, 'adminPapers')
  const root = releaseLinks(review).root
  const previous = review.previous
  const pr = topicPullRequest(review, review.pullRequest)
  return <>
    {previous && <div className="publication-links">
      <a href={deskHref(locale, query, previous.id)}>{t.deskPrevious} <code>{previous.commit.slice(0, 10)}</code></a>
      <a href={releaseLinks({ ...review, commit: previous.commit }).pdf} target="_blank" rel="noreferrer">{t.deskPreviousPdf}</a>
      <a href={root + '/compare/' + previous.commit + '...' + review.commit} target="_blank" rel="noreferrer">{t.deskCompare}</a>
    </div>}
    {review.status === 'returned' && <div className="publication-revision">
      <p>{t.deskRevise}</p>
      <div className="publication-links">
        <a href={root + '/edit/main/paper/note.tex'} target="_blank" rel="noreferrer">{t.deskEdit}</a>
        {pr && <a href={pr} target="_blank" rel="noreferrer">{t.deskPr}</a>}
        <a href={'https://github.com/lean4human/problems-problems/issues?q=' + review.problem} target="_blank" rel="noreferrer">{t.deskMath}</a>
      </div>
    </div>}
  </>
}

function Evidence({ locale, review, files }: EditionProps & { files?: Originals }) {
  const { work } = review
  const t = messages(locale, 'adminPapers')
  const root = releaseLinks(review).root
  const problem = files?.problem
  const proof = problem && [...problem.proofs, ...problem.disproofs].find(entry => entry.proofSha === work.proof_sha)
  return <section className="publication-evidence">
    <h4>{t.deskEvidence}</h4>
    <div className="publication-links">
      <a href={root} target="_blank" rel="noreferrer">{t.deskRepository}</a>
      {work.github_pull && <a href={root + '/pull/' + work.github_pull} target="_blank" rel="noreferrer">PR #{work.github_pull}</a>}
      <a href={root + '/commit/' + work.first_merge} target="_blank" rel="noreferrer">{t.deskFirstProof}</a>
      <a href={root + '/commit/' + work.proof_sha} target="_blank" rel="noreferrer">{t.proof} · {work.proof_sha.slice(0, 10)}</a>
      <a href={proof?.runUrl?.startsWith(root + '/actions/runs/') ? proof.runUrl :
        problemHref(locale, review.problem) + (problem?.status === 'disproved' ? '#disproofs' : '#proofs')}
        target="_blank" rel="noreferrer">{t.deskReceipt}</a>
    </div>
    <dl>
      <dt>{t.deskFirstAuthor}</dt><dd>{problem?.acceptedSolution?.login} · GitHub {work.first_github_id}</dd>
      <dt>{t.deskSubmitter}</dt><dd>{work.github_submitter ? 'GitHub ' + work.github_submitter : review.submitterRef ?? t.unknown}</dd>
      {review.uploader && <><dt>{t.deskUploader}</dt><dd>{review.uploader}</dd></>}
      <dt>{t.deskAuthors}</dt>
      <dd><ol>{work.authors?.map((author, index) => <li key={index}>
        <strong><bdi>{author.name}</bdi></strong> {author.affiliation} {author.orcid}
        <div>{work.authorship?.contributions?.[index] ?? t.unknown}</div>
      </li>) ?? t.unknown}</ol></dd>
      <dt>{t.deskAi}</dt><dd>{work.authorship?.ai_use ?? t.unknown}</dd>
      <dt>{t.deskLicense}</dt><dd>{work.license ?? t.unknown}</dd>
      <dt>{t.deskRights}</dt><dd>{authorizationDigest(review) ? t.deskReady : t.deskInactive} · {t['deskSource_' + review.rightsSource] ?? t.unknown}
        {review.consentRevision != null && <> · r{review.consentRevision}</>}</dd>
      <dt>{t.deskApplication}</dt><dd>{review.evidence ?? t.unknown}</dd>
    </dl>
    <details><summary>{t.deskHashes}</summary>
      <dl>{[[t.deskTarget, work.target_sha256], ['PDF', work.pdf.sha256], ['TeX', work.tex_sha256], ['ZIP', work.source.sha256]]
        .map(([label, hash]) => <div key={label}><dt>{label}</dt><dd><code>{hash}</code></dd></div>)}</dl>
    </details>
  </section>
}

function Decision(props: EditionProps & { files?: Originals; preview?: File }) {
  const { locale, subject, review, files, preview, onError, onChange, draft, onDraft } = props
  const t = messages(locale, 'adminPapers')
  const { id, commit, revision } = review
  const matching = draft && draft.subject === subject && draft.id === id && draft.commit === commit && draft.revision === revision
  const note = matching ? draft.note : review.status === 'returned' ? review.reason ?? '' : ''
  const pull = matching ? draft.pull : ''
  const [rights, setRights] = useState(false)
  const [busy, setBusy] = useState(false)
  const [validation, setValidation] = useState('')
  const active = useRef<AbortController | null>(null)
  useEffect(() => () => active.current?.abort(), [])
  useEffect(() => {
    if (review.status !== 'claimed' || !review.leaseUntil || review.leaseUntil <= Date.now()) return
    const timer = window.setTimeout(() => { if (!active.current) onError('deskExpired') }, review.leaseUntil - Date.now())
    return () => window.clearTimeout(timer)
  }, [review, onError])

  async function decide(action: PublicationAction) {
    if (active.current) return
    const controller = new AbortController()
    active.current = controller
    setBusy(true)
    setValidation('')
    const decision = action === 'approve' ? { action, rightsVerified: rights, evidence: note }
      : { action, reason: note, pullRequest: pull }
    try {
      const response = await decidePublication(subject, review, decision, controller.signal, files, preview)
      if (!controller.signal.aborted) onChange(response)
    } catch (error) {
      if (controller.signal.aborted) return
      const code = errorCode(error, 'deskUnconfirmed')
      if (code === 'invalidPull' || code === 'incomplete') setValidation(code)
      else onError(code)
    } finally {
      active.current = null
      if (!controller.signal.aborted) setBusy(false)
    }
  }

  const actions = publicationActions(review)
  const canApprove = actions.includes('approve')
  const ready = mayApprove(review, files, preview)
  return <section className="publication-decision">
    <h4>{t.deskDecision}</h4>
    <p>{t.deskLimits}</p>
    {review.status === 'claimed' && review.leaseUntil && <p>{t.deskUntil} {time(locale, review.leaseUntil)}</p>}
    {actions.includes('claim') && <p>{t.deskClaim}</p>}
    {actions.includes('resume') && <p>{t.deskResume}</p>}
    {actions.includes('cancel') && <p>{t.deskCancel}</p>}
    <fieldset disabled={busy}>
      {actions.some(action => action !== 'claim' && action !== 'resume') && <>
        <label>{actions.includes('cancel') ? t.deskCancelReason : t.deskNote}
          <textarea value={note} rows={5} maxLength={2000} placeholder={t.deskExample}
            onChange={e => onDraft({ subject, id, commit, revision, note: e.target.value, pull })} />
        </label>
        {actions.includes('return') && <label>{review.status === 'returned' ? t.deskLinkPr : t.deskOptionalPr}
          <input type="url" placeholder={releaseLinks(review).root + '/pull/…'} value={pull}
            onChange={e => onDraft({ subject, id, commit, revision, note, pull: e.target.value })} />
        </label>}
        {canApprove && <>
          <label className="publication-check">
            <input type="checkbox" checked={rights} disabled={!ready} onChange={e => setRights(e.target.checked)} />
            {t.deskAttest}
          </label>
          {!ready && <p>{authorizationDigest(review) ? t.deskReadFirst : t.deskMissing}</p>}
          <p>{t.deskSeparate}</p>
        </>}
      </>}
      <div className="publication-links">
        {actions.map(action => <button type="button" key={action}
          className={action === 'approve' || action === 'claim' ? 'primary-button' : 'secondary-button'}
          disabled={(action === 'approve' && (!ready || !rights || !!pull.trim()))
            || (action !== 'claim' && action !== 'release' && action !== 'resume' && !note.trim())
            || (action === 'return' && review.status === 'returned' && !pull.trim())}
          onClick={() => void decide(action)}>
          {review.status === 'returned' ? t.deskLinkPr : t['desk_' + action]}
        </button>)}
      </div>
    </fieldset>
    {busy && <p role="status">{t.deskSaving}</p>}
    {validation && <p role="alert">{t[validation]}</p>}
  </section>
}
