import { useEffect, useId, useRef, useState } from 'react'
import { Check, ClipboardCopy, Download, FileCode2, LoaderCircle, Quote, Share2 } from 'lucide-react'
import { messages } from './messages'
import {
  buildCitationText, buildGitHubReadmeSnippet, buildTrophyFilename, buildVoluntaryXShareUrl,
  type TrophySubject,
} from './trophyCard'
import './shareHonor.css'

type Result = 'downloaded' | 'exportFailed' | 'citation' | 'readme' | 'manualCitation' | 'manualReadme'

// Keep the object URL alive long enough for the browser to start the download.
const revokeDelay = 10_000

function saveBlob(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = url
  link.download = filename
  link.hidden = true
  let clicked = false
  try {
    document.body.append(link)
    link.click()
    clicked = true
  } finally {
    link.remove()
    if (clicked) setTimeout(() => URL.revokeObjectURL(url), revokeDelay)
    else URL.revokeObjectURL(url)
  }
}

// Download, cite or voluntarily share one public honor. Feedback belongs to the
// subject it was produced for, so a new subject starts with an empty status line.
// An export or copy that settles after unmount or a subject change is dropped:
// it neither downloads nor overwrites the new subject's status or manual copy field.
export function ShareHonorBar({ subject, variant = 'featured' }: { subject: TrophySubject; variant?: 'featured' | 'compact' }) {
  const copy = messages(subject.locale, 'leaderboard')
  const work = subject.kind === 'paper_work'
  const headingId = useId()
  const citation = buildCitationText(subject)
  const readme = buildGitHubReadmeSnippet(subject)
  // The citation lists every shown field and the permalink, so it identifies the subject.
  const key = citation
  const [feedback, setFeedback] = useState<{ key: string; result: Result }>()
  const [exporting, setExporting] = useState(false)
  const busy = useRef(false)
  const mountedRef = useRef(true)
  const activeKeyRef = useRef(key)
  activeKeyRef.current = key
  // Bumped when the subject changes or the bar unmounts; pending work from an older generation is stale.
  const generationRef = useRef(0)
  const manualField = useRef<HTMLTextAreaElement>(null)
  const result = feedback?.key === key ? feedback.result : undefined
  const manualText = result === 'manualCitation' ? citation : result === 'manualReadme' ? readme : undefined

  useEffect(() => {
    if (!manualText) return
    manualField.current?.focus()
    manualField.current?.select()
  }, [feedback, manualText])

  useEffect(() => {
    mountedRef.current = true
    return () => { mountedRef.current = false }
  }, [])

  useEffect(() => () => {
    generationRef.current += 1
    busy.current = false
    setExporting(false)
  }, [key])

  const current = (runGen: number, runKey: string) =>
    mountedRef.current && generationRef.current === runGen && activeKeyRef.current === runKey

  async function download() {
    if (busy.current) return
    const runGen = generationRef.current
    const runKey = key
    busy.current = true
    setExporting(true)
    try {
      const { exportTrophyCardPng } = await import('./trophyCardPng')
      const blob = await exportTrophyCardPng(subject)
      if (!current(runGen, runKey)) return
      saveBlob(blob, buildTrophyFilename(subject))
      setFeedback({ key: runKey, result: 'downloaded' })
    } catch {
      if (current(runGen, runKey)) setFeedback({ key: runKey, result: 'exportFailed' })
    } finally {
      if (mountedRef.current && generationRef.current === runGen) {
        busy.current = false
        setExporting(false)
      }
    }
  }

  async function copyText(text: string, done: Result, manual: Result) {
    const runGen = generationRef.current
    const runKey = key
    let outcome: Result
    try {
      await navigator.clipboard.writeText(text)
      outcome = done
    } catch {
      outcome = manual
    }
    if (current(runGen, runKey)) setFeedback({ key: runKey, result: outcome })
  }

  const status = {
    downloaded: copy.shareDownloaded,
    exportFailed: copy.shareDownloadFailed,
    citation: copy.shareCitationCopied,
    readme: copy.shareReadmeCopied,
    manualCitation: copy.shareManualCopy,
    manualReadme: copy.shareManualCopy,
  }
  const copied = (done: Result) => result === done
    ? <Check size={15} aria-hidden="true" /> : null

  return <div className="share-honor" data-variant={variant} role="group" aria-labelledby={headingId}>
    <div className="share-honor-heading">
      <p id={headingId} className="share-honor-title engraved-label"><Share2 size={13} aria-hidden="true" />{copy.shareTitle}</p>
      {variant === 'featured' && <p className="share-honor-note">{work ? copy.shareWorkNote : copy.shareNote}</p>}
    </div>
    <div className="share-honor-actions">
      {/* aria-disabled, not disabled: a disabled button would drop keyboard focus to the page body. */}
      <button type="button" className="secondary-button share-honor-download" onClick={() => void download()}
        aria-disabled={exporting || undefined} aria-busy={exporting}>
        {exporting ? <LoaderCircle className="share-honor-spinner" size={15} aria-hidden="true" />
          : copied('downloaded') ?? <Download size={15} aria-hidden="true" />}
        {exporting ? copy.shareDownloading : work ? copy.shareWorkDownload : copy.shareDownload}
      </button>
      <button type="button" className="secondary-button" onClick={() => void copyText(citation, 'citation', 'manualCitation')}>
        {copied('citation') ?? <Quote size={15} aria-hidden="true" />}{copy.shareCitation}
      </button>
      <button type="button" className="secondary-button" onClick={() => void copyText(readme, 'readme', 'manualReadme')}>
        {copied('readme') ?? <FileCode2 size={15} aria-hidden="true" />}{copy.shareReadme}
      </button>
      <a className="secondary-button" href={buildVoluntaryXShareUrl(subject)} target="_blank" rel="noreferrer">
        <Share2 size={15} aria-hidden="true" />{copy.shareX}<span className="visually-hidden"> {copy.shareNewTab}</span>
      </a>
    </div>
    <p className="share-honor-status" role="status" data-tone={result === 'exportFailed' ? 'error' : undefined}>
      {result && <>{result === 'manualCitation' || result === 'manualReadme'
        ? <ClipboardCopy size={14} aria-hidden="true" /> : null}{status[result]}</>}
    </p>
    {manualText && <textarea ref={manualField} className="share-honor-manual" readOnly spellCheck={false}
      rows={Math.min(manualText.split('\n').length, 8)} value={manualText}
      aria-label={result === 'manualReadme' ? copy.shareReadmeText : copy.shareCitationText} />}
  </div>
}
