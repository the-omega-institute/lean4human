import { useLayoutEffect, useMemo, useRef, useState } from 'react'
import { BookOpenText, Check, Copy, FileCode2, FileText, Link2, WrapText } from 'lucide-react'
import { WorkProblem } from './ProblemsPage'
import type { Locale } from './locale'
import { problemHref } from './problems'
import { hasTextFormula, sourceLines, textReading, readingFragment, readingTarget, type Reading, type ReadingLocation } from './paperLocations'
import { MathText } from './MathText'
import { PaperPdf } from './PaperPdf'
import './paperReading.css'

type Props = {
  chapter?: boolean
  data: Pick<Reading, 'locations' | 'problems' | 'pdf'>
  text?: string | null; locale: Locale; copy: Record<string, string>; chapterLink: string
}

function RawTools({ text, copy, lineCount, wrap, toggleWrap }: Pick<Props, 'copy'> & {
  text: string; lineCount: number; wrap: boolean; toggleWrap: () => void
}) {
  const [result, setResult] = useState<'copied' | 'manual'>()
  const manual = useRef<HTMLTextAreaElement>(null)
  async function copySource() {
    try {
      await navigator.clipboard.writeText(text)
      setResult('copied')
    } catch {
      setResult('manual')
      manual.current?.select()
    }
  }
  useLayoutEffect(() => {
    if (result === 'manual') manual.current?.select()
  }, [result])

  return <>
    <div className="reading-raw-tools">
      <span>{copy.readingLines.replace('{count}', String(lineCount))}</span>
      <button type="button" aria-pressed={wrap} onClick={toggleWrap}><WrapText size={15} />{copy.readingWrap}</button>
      <button type="button" onClick={copySource}>
        {result === 'copied' ? <Check size={15} /> : <Copy size={15} />}
        <span role="status">{result === 'copied' ? copy.discoverCopied : copy.discoverCopy}</span>
      </button>
    </div>
    {result === 'manual' && <label>{copy.discoverSelect}
      <textarea ref={manual} readOnly value={text} onFocus={event => event.currentTarget.select()} />
    </label>}
  </>
}

export function PaperReading({ data, text, copy, locale, chapterLink, chapter }: Props) {
  const prefix = readingFragment(chapter)
  const [active, setActive] = useState(() => readingTarget(location.hash, chapter))
  const selected = data.locations.find(row => row.id === active)
  const pdfMode = !text && Boolean(data.pdf)
  const [raw, setRaw] = useState(() => Boolean(text && !hasTextFormula(text)))
  const [wrap, setWrap] = useState(true)
  const [page, setPage] = useState<number>(selected?.pdf?.[0]?.page ??
    (history.state?.paperHash === data.pdf?.sha256 ? history.state?.paperPage : undefined) ??
    data.locations[0]?.pdf?.[0]?.page ?? 1)
  const pane = useRef<HTMLDivElement>(null)
  const [compact,setCompact] = useState(false)
  const numbers = new Map(data.locations.map((row,i) => [row.id, i+1]))
  const problems = new Map(data.problems.map(p => [p.problemId, p]))
  const { parts, notes } = useMemo(() => textReading(text ?? '', data.locations), [text, data.locations])
  const lines = useMemo(() => raw && text ? sourceLines(parts ?? [{ start: 0, body: text, ids: [], markers: [] }]) : null,
    [raw, text, parts])
  const visible = pdfMode ? data.locations.filter(row => row.pdf?.some(p => p.page === page)) : notes

  function select(row: ReadingLocation) {
    setActive(row.id)
    history.replaceState({...history.state, paperPdf: pdfMode, paperPage: page}, '', chapterLink + prefix + row.id)
    if (row.id === active) marker(row.id)?.scrollIntoView({block:'center'})
  }
  function marker(id: string) {
    return pane.current?.querySelector('#' + CSS.escape('source-' + id))
  }
  useLayoutEffect(() => {
    if (data.pdf && page > data.pdf.pageCount) setPage(1)
    history.replaceState({...history.state, paperHash:data.pdf?.sha256, paperPage:page},'')
  }, [pdfMode, page, data.pdf])
  useLayoutEffect(() => {
    const root = pane.current
    if (!root) return
    const layout = () => {
      const narrow = root.clientWidth < 730
      setCompact(narrow)
      if (narrow) return
      const top = root.getBoundingClientRect().top
      let bottom = 0
      const offsets = Array.from(root.querySelectorAll<HTMLElement>('aside .reading-note'), el => {
        const anchor = marker(el.dataset.id!)
        const target = anchor ? anchor.getBoundingClientRect().top - top : 0
        const start = Math.max(bottom, target)
        const margin = start - bottom
        bottom = start + el.getBoundingClientRect().height
        return {el, margin}
      })
      for (const {el,margin} of offsets) el.style.marginTop = margin + 'px'
    }
    layout()
    const observer = new ResizeObserver(layout)
    observer.observe(root)
    for (const node of root.querySelectorAll('.reading-note,.reading-source,.reading-sheet')) observer.observe(node)
    return () => observer.disconnect()
  }, [data, parts, pdfMode, page, compact, raw, wrap])
  useLayoutEffect(() => {
    if (active) marker(active)?.scrollIntoView({block: 'nearest', inline: 'nearest'})
  }, [active, pdfMode, page])

  function note(row: ReadingLocation) {
    const p = problems.get(row.problemId)!
    const code = p.problemId.match(/^L4H-\d{8}-\d{6}-([A-Za-z0-9]+)-/)?.[1]
    return <div className="reading-note" key={row.id} data-id={row.id} id={prefix.slice(1) + row.id}
      data-active={active === row.id || undefined}>
      <button className="reading-marker" title={copy.readingSource}
        aria-label={`${numbers.get(row.id)} ${copy.readingSource} ${p.title}`}
        onClick={() => select(row)}>{numbers.get(row.id)}</button>
      <div>
        <WorkProblem id={p.problemId} title={p.title} locale={locale} />
        <div className="reading-status">
          <span data-proof={p.status}>{copy['proof-' + p.status]}</span>
          <a title={p.problemId} href={problemHref(locale,p.problemId)} onClick={() => select(row)}>{code ? 'L4H-' + code : p.problemId}</a>
        </div>
        <a href={chapterLink + prefix + row.id} className="reading-reference" title={copy.readingSource}
          onClick={e => { if (!e.metaKey && !e.ctrlKey) { e.preventDefault(); select(row) } }}>
          <Link2 size={13} aria-hidden="true" /> {row.locator}
        </a>
        {pdfMode && !row.pdf?.find(p => p.page === page)?.rects.length && <small>{copy.readingOnPage}</small>}
        {pdfMode && (row.pdf?.length ?? 0) > 1 && <div className="reading-pages">{row.pdf?.map(p =>
          <button key={p.page} onClick={() => { select(row); setPage(p.page) }} aria-pressed={page === p.page}>{copy.treePages} {p.page}</button>)}</div>}
      </div>
    </div>
  }

  function sourceMarker(row: ReadingLocation) {
    return <button key={row.id} id={'source-' + row.id} className="reading-marker"
      aria-label={`${numbers.get(row.id)} ${problems.get(row.problemId)!.title}`}
      aria-pressed={active === row.id} title={problems.get(row.problemId)!.title}
      onClick={() => select(row)}>{numbers.get(row.id)}</button>
  }

  return <div className="reading-desk" data-text={text ? true : undefined}>
    <div className="reading-tools">
      {text ? <>
        <button type="button" aria-pressed={raw} onClick={() => setRaw(true)}><FileCode2 size={16} /> {copy.readingRaw}</button>
        <button type="button" aria-pressed={!raw} onClick={() => setRaw(false)}><BookOpenText size={16} /> {copy.readingText}</button>
      </> : pdfMode && <span><FileText size={16} /> PDF</span>}
      {(pdfMode || visible.length > 0) && <strong>{copy.readingProblems} ({new Set(visible.map(row => row.problemId)).size})</strong>}
    </div>
    {active && !selected && <p role="status">{copy.readingMissing}</p>}
    {selected && !(pdfMode ? selected.pdf?.length : selected.text) && <div className="reading-alternative">
      <small>{copy.readingElsewhere}</small>{note(selected)}
    </div>}
    <div ref={pane} className={'reading-spread' + (pdfMode ? ' reading-pdf' : '')}>
      {pdfMode && data.pdf ? <PaperPdf source={data.pdf.url} copy={copy} page={page} changePage={setPage}
        positions={visible} active={active} numbers={numbers} select={id => select(data.locations.find(row => row.id === id)!)} />
        : lines && text ? <div className="reading-source reading-raw">
          <RawTools text={text} copy={copy} lineCount={lines.length} wrap={wrap} toggleWrap={() => setWrap(!wrap)} />
          {!parts && <p role="alert">{copy.readingMissing}</p>}
          <div className="reading-lines" data-wrap={wrap} tabIndex={wrap ? undefined : 0} aria-label={copy.readingRaw}>
            {lines.map(({ runs, markers }, i) => <div key={i} className="reading-line">
              <span className="reading-number" aria-hidden="true" data-line={i+1} />
              <code>{runs.map((run, j) =>
                <span key={j} data-active={run.ids.includes(active) || undefined}>{run.body}</span>)}
                {markers.map(sourceMarker)}
              </code>
              {compact && markers.length > 0 && <div className="reading-inline">{markers.map(note)}</div>}
            </div>)}
          </div>
        </div>
        : parts ? <div className="reading-source">{parts.map(part => <span key={part.start}
          className={part.markers.length && /^(?:\$\$[\s\S]*\$\$|\\\[[\s\S]*\\\])$/.test(part.body.trim()) ? 'reading-equation' : undefined}>
          <span data-active={part.ids.includes(active) || undefined}>
            <MathText text={part.body} inline />
          </span>
          {part.markers.map(sourceMarker)}
          {compact && part.markers.length > 0 && <div className="reading-inline">{part.markers.map(note)}</div>}
        </span>)}</div>
          : <div><p role="alert">{copy.readingMissing}</p>{text && <MathText text={text} />}</div>}
      {(pdfMode || (visible.length > 0 && (!compact || !parts))) &&
        <aside aria-label={copy.readingProblems}>{visible.map(note)}</aside>}
    </div>
  </div>
}
