import { useEffect, useRef, useState } from 'react'
import type { FormEvent } from 'react'
import {
  ArrowLeft, ArrowRight, ArrowUpRight, BookOpen, CircleCheck,
  CircleDashed, CircleX, Code2, Copy, GitCommitHorizontal, LibraryBig, Search, X,
} from 'lucide-react'
import { messages } from './messages'
import { navigateTo, pageHref, type Locale } from './locale'
import problemFormulas from './problemFormulas.json'
import {
  addTagFilter, backgroundFilters, browseProblems, CatalogError, catalogCollections, catalogHref, contributionEvidence, contributionHref, contributionPrompt, literatureRoleLabel, maxTagKeyBytes, maxTagFilters,
  problemFormula, problemHref, problemRoute, readProblem, readTags, selectedTag, sameTag, statusFilters, tagCategories, tagName, tagOptions,
} from './problems'
import type { ProblemDetail, ProblemFilters, ProblemPage, Proof, ProofStatus, StatusFilter, TagCategory, ProblemTag } from './problems'
import { ProblemContext } from './ProblemContext'
import './problems.css'

const statusIcons: Record<StatusFilter, typeof CircleCheck> = {
  unproved: CircleDashed, proved: CircleCheck, disproved: CircleX, all: LibraryBig,
}

function Status({ status, text }: { status: ProofStatus; text: string }) {
  const Icon = statusIcons[status]
  return <span className="problem-status" data-status={status}><Icon size={14} aria-hidden="true" />{text}</span>
}

function useCatalogRequest<T>(load: (signal: AbortSignal) => Promise<T>) {
  const [result, setResult] = useState<{ data: T } | { error: unknown }>()
  const [attempt, setAttempt] = useState(0)
  useEffect(() => {
    const request = new AbortController()
    void load(request.signal).then(
      data => { if (!request.signal.aborted) setResult({ data }) },
      error => { if (!request.signal.aborted) setResult({ error }) },
    )
    return () => request.abort()
  }, [load, attempt])
  const retry = () => { setResult(undefined); setAttempt(n => n + 1) }
  return { result, retry }
}

export function ProblemsPage({ locale, url }: { locale: Locale; url: URL }) {
  const route = problemRoute(url)
  if (route.rawIdentifier !== undefined) {
    return <ProblemArticle key={url.pathname} identifier={route.identifier} locale={locale} contribute={route.contribute} />
  }
  return <ProblemIndex locale={locale} filters={route.filters} />
}

function ProblemIndex({ locale, filters }: { locale: Locale; filters: ProblemFilters }) {
  const t = messages(locale, 'problems')
  const start = { ...filters, before: undefined, after: undefined }
  const activeQuery = catalogHref(locale, filters)
  return <main className="problem-index catalog-frame">
    <header className="catalog-heading">
      <h1>{t.title}</h1>
      <SearchForm key={filters.q} locale={locale} filters={start} />
    </header>
    <a className="catalog-skip" href="#catalog-results">{t.browse}</a>
    <aside className="catalog-filters" aria-label={t.filters}>
      <div>
        <h2 id="proof-status-heading">{t.status}</h2>
        <nav aria-labelledby="proof-status-heading">
          {statusFilters.map(status => {
            const Icon = statusIcons[status]
            return <a key={status} href={catalogHref(locale, { ...start, status })}
              aria-current={filters.status === status ? 'true' : undefined}>
              <Icon size={16} aria-hidden="true" />{t[status]}
            </a>
          })}
        </nav>
      </div>
      <div>
        <h2 id="literature-heading">{t.background}</h2>
        <nav aria-labelledby="literature-heading">
          <a href={catalogHref(locale, { ...start, background: undefined })}
            aria-current={!filters.background ? 'true' : undefined}>{t.backgroundAll}</a>
          {backgroundFilters.map(background => <a key={background} href={catalogHref(locale, { ...start, background })}
            aria-current={filters.background === background ? 'true' : undefined}>{t[background]}</a>)}
        </nav>
      </div>
      <TagPicker key={JSON.stringify([locale, filters.subjects, filters.tags])} locale={locale} filters={start} />
    </aside>
    <section className="catalog-results" id="catalog-results" tabIndex={-1} aria-label={t.index}>
      <CatalogResults key={activeQuery} locale={locale} filters={filters} />
    </section>
  </main>
}

function SearchForm({ locale, filters }: { locale: Locale; filters: ProblemFilters }) {
  const t = messages(locale, 'problems')
  const [query, setQuery] = useState(filters.q)
  function search(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    navigateTo(catalogHref(locale, { ...filters, q: query.trim() }))
  }
  return <form className="catalog-search" onSubmit={search} role="search" aria-label={t.search}>
    <Search size={18} aria-hidden="true" />
    <input type="search" aria-label={t.searchHint} placeholder={t.searchHint}
      maxLength={120} value={query} onChange={event => setQuery(event.target.value)} />
    <button type="submit">{t.search}</button>
  </form>
}

function TagPicker({ locale, filters }: { locale: Locale; filters: ProblemFilters }) {
  const t = messages(locale, 'problems')
  const [load] = useState(() => (signal: AbortSignal) => readTags(locale, filters, signal))
  const { result, retry } = useCatalogRequest(load)
  const available = result && 'data' in result ? result.data : []
  const [category, setCategory] = useState<TagCategory>('subject')
  const [selection, setSelection] = useState('')
  const [manualKey, setManualKey] = useState('')
  const choices = available.filter(tag => tag.category === category && !filters.tags.some(selected => sameTag(selected, tag)))
  const manual = selection === 'manual'
  const href = addTagFilter(locale, filters, { category, key: manual ? manualKey : selection.slice(4) })
  const collections = catalogCollections(available)

  function add(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (href) navigateTo(href)
  }
  const selected = [
    ...filters.subjects.map(key => ({
      key: 'legacy:' + key, tag: selectedTag(available, key), fallback: key,
      group: t.legacySubjects, href: catalogHref(locale, { ...filters, subjects: filters.subjects.filter(subject => subject !== key) }),
    })),
    ...filters.tags.map(filter => ({
      key: filter.category + ':' + filter.key, tag: selectedTag(available, filter.key, filter.category), fallback: filter.key,
      group: t[filter.category], href: catalogHref(locale, { ...filters, tags: filters.tags.filter(tag => !sameTag(tag, filter)) }),
    })),
  ]
  return <div className="catalog-tag-picker">
    <h2 id="catalog-tag-heading">{t.tags}</h2>
    {selected.length < maxTagFilters && <form className="catalog-tag-form" onSubmit={add}>
      <div className="catalog-tag-control">
        <select aria-label={t.tagCategory} value={category} onChange={event => {
          setCategory(event.target.value as TagCategory)
          setSelection('')
          setManualKey('')
        }}>
          {tagCategories.map(group => <option key={group} value={group}>{t[group]}</option>)}
        </select>
        <select aria-labelledby="catalog-tag-heading" value={selection} onChange={event => setSelection(event.target.value)}>
          <option value="" disabled>{t.tagHint}</option>
          {tagOptions(choices, locale).map(({ tag, label }) =>
            <option key={tag.key} value={'key:' + tag.key}>{label}</option>)}
          <option value="manual">{t.tagExact}</option>
        </select>
        {manual && <input aria-label={t.tagExact} placeholder={t.tagExact} maxLength={maxTagKeyBytes}
          value={manualKey} onChange={event => setManualKey(event.target.value)} />}
      </div>
      <button type="submit" disabled={!href}>{t.add}</button>
    </form>}
    {result && 'error' in result && <p role="alert">{t.tagsUnavailable} <button type="button" onClick={retry}>{t.retry}</button></p>}
    {selected.length > 0 && <ul className="catalog-tags">
      {selected.map(({ key, tag, group, href, fallback }) => {
        const label = group + ' · ' + (tag ? tagName(tag, locale) : fallback)
        return <li key={key}><a aria-label={t.remove.replace('{tag}', () => label)} href={href}>
          {label}<X size={12} aria-hidden="true" />
        </a></li>
      })}
    </ul>}
    {collections.length > 0 && <nav aria-label={t.collection}>{collections.map(({ name, tags }) =>
      <a key={name} href={catalogHref(locale, { status: 'all', q: '', subjects: [], tags })}>{t[name]}</a>
    )}</nav>}
  </div>
}

function TagLinks({ tags, locale, filters }: { tags: ProblemTag[]; locale: Locale; filters: ProblemFilters }) {
  const t = messages(locale, 'problems')
  if (!tags.length) return null
  return <ul className="catalog-tags catalog-row-tags" aria-label={t.tags}>
    {tagOptions(tags, locale).map(({ tag, label }) => {
      const href = addTagFilter(locale, filters, tag)
      return <li key={tag.category + ':' + tag.key} title={t[tag.category] + ' · ' + label}>
        {href ? <a href={href}>{label}</a> : <span>{label}</span>}
      </li>
    })}
  </ul>
}

function CatalogResults({ locale, filters }: { locale: Locale; filters: ProblemFilters }) {
  const t = messages(locale, 'problems')
  const [load] = useState(() => (signal: AbortSignal) => browseProblems(locale, filters, signal))
  const { result, retry } = useCatalogRequest<ProblemPage>(load)
  const reset: ProblemFilters = { status: 'all', q: '', subjects: [], tags: [] }
  if (!result) return <div className="catalog-message" role="status"><p>{t.loading}</p></div>
  if ('error' in result) {
    const invalid = result.error instanceof CatalogError && result.error.status === 400
    return <div className="catalog-message" role="alert">
      <h3>{invalid ? t.invalid : t.unavailable}</h3>
      {invalid ? <a href={catalogHref(locale, reset)}>{t.clear} <ArrowRight size={15} aria-hidden="true" /></a>
        : <button onClick={retry}>{t.retry}</button>}
    </div>
  }
  if (!result.data.problems.length) {
    const narrowed = Boolean(filters.q || filters.background || filters.subjects.length || filters.tags.length || filters.before || filters.after)
    return <div className="catalog-message" role="status">
      <BookOpen size={24} aria-hidden="true" />
      <h3>{narrowed ? t.noMatches : t[filters.status + 'Empty']}</h3>
      {filters.status !== 'all' || narrowed
        ? <a href={catalogHref(locale, reset)}>{t.viewAll} <ArrowRight size={15} aria-hidden="true" /></a>
        : <p>{t.emptyNote}</p>}
    </div>
  }
  const { problems, previousAfter, nextBefore } = result.data
  return <>
    <div className="catalog-columns" aria-hidden="true">
      <span>{t.proposition}</span><span>{t.tags}</span><span>{t.status}</span>
    </div>
    <ol className="catalog-list" aria-label={t.index}>
      {problems.map(problem => <CatalogRow key={problem.problemId} problem={problem} locale={locale} filters={filters} />)}
    </ol>
    {(previousAfter || nextBefore) && <nav className="catalog-pagination" aria-label={t.pagination}>
      {previousAfter && <a href={catalogHref(locale, { ...filters, before: undefined, after: previousAfter })}><ArrowLeft size={15} aria-hidden="true" />{t.previous}</a>}
      {nextBefore && <a href={catalogHref(locale, { ...filters, before: nextBefore, after: undefined })}>{t.next}<ArrowRight size={15} aria-hidden="true" /></a>}
    </nav>}
  </>
}

function CatalogRow({ problem, locale, filters }: {
  problem: ProblemPage['problems'][number]; locale: Locale; filters: ProblemFilters
}) {
  const t = messages(locale, 'problems')
  const [preview, setPreview] = useState<'unopened' | 'open' | 'closed'>('unopened')
  const expanded = preview === 'open'
  const href = problemHref(locale, problem.problemId)
  const panelId = 'preview-' + problem.problemId
  const toggleText = expanded ? t.hidePreview : t.showPreview
  return <li className="catalog-row">
    <div className="catalog-row-summary">
      <a href={href} className="catalog-row-link">
        <strong>{problem.title}</strong>
        <ProblemContext literature={problem.literature} locale={locale} status={problem.status} />
        <span className="catalog-identifier">{problem.problemId}</span>
      </a>
      <TagLinks tags={problem.tags} locale={locale} filters={filters} />
      <div className="catalog-row-actions">
        <Status status={problem.status} text={t[problem.status]} />
        <button type="button" aria-expanded={expanded} aria-controls={panelId}
          aria-label={toggleText + ' · ' + problem.title}
          onClick={() => setPreview(expanded ? 'closed' : 'open')}>{toggleText}</button>
      </div>
    </div>
    <div id={panelId} className="catalog-preview" hidden={!expanded}>
      {preview !== 'unopened' && <ProblemPreview locale={locale} identifier={problem.problemId} />}
    </div>
  </li>
}

function ProblemPreview({ locale, identifier }: { locale: Locale; identifier: string }) {
  const t = messages(locale, 'problems')
  const [load] = useState(() => (signal: AbortSignal) => readProblem(locale, identifier, signal))
  const { result, retry } = useCatalogRequest(load)
  if (!result) return <p role="status">{t.previewLoading}</p>
  if ('error' in result) {
    if (result.error instanceof CatalogError && result.error.status === 404) return <p role="status">{t.missing}</p>
    return <>
      <p role="alert">{t.previewUnavailable}</p>
      <button className="catalog-more" type="button" onClick={retry}>{t.retry}</button>
    </>
  }
  const { statement, assumptions } = result.data
  return <>
    <h3>{t.statement}</h3>
    <ProblemMath text={statement} />
    {assumptions && <>
      <h3>{t.assumptions}</h3>
      <ProblemMath text={assumptions} />
    </>}
    <a className="catalog-text-link" href={problemHref(locale, identifier)}>
      {t.openProblem}<ArrowRight size={15} aria-hidden="true" />
    </a>
  </>
}

function ProblemMath({ text, wrap = false }: { text: string; wrap?: boolean }) {
  const paragraph = useRef<HTMLParagraphElement>(null)
  useEffect(() => {
    const element = paragraph.current
    if (!element || !/\$|\\(?:\(|\[)/.test(text)) return

    let active = true
    void Promise.all([
      import('katex/contrib/auto-render'),
      import('katex/dist/katex.min.css'),
    ]).then(([{ default: renderMath }]) => {
      if (!active) return
      renderMath(element, {
        delimiters: [
          { left: '$$', right: '$$', display: true },
          { left: '\\[', right: '\\]', display: true },
          { left: '$', right: '$', display: false },
          { left: '\\(', right: '\\)', display: false },
        ],
        trust: false,
        // Keep the mathematical line breaks and let narrow screens wrap within each line.
        preProcess: wrap
          ? math => math.replaceAll('\\left(', '\\bigl(').replaceAll('\\right)', '\\bigr)')
            .replaceAll('\n', '\\newline\\quad ')
          : undefined,
        strict: wrap ? code => code === 'newLineInDisplayMode' ? 'ignore' : 'warn' : undefined,
      })
    }, () => { /* The original text remains visible if the assets fail to load. */ })
    return () => { active = false }
  }, [text, wrap])

  // KaTeX updates this paragraph's descendants. Replace the node if its input changes.
  const className = wrap ? 'problem-math problem-math--wrap' : 'problem-math'
  return <p key={String(wrap) + text} className={className} ref={paragraph}>{text}</p>
}

function ProblemArticle({ identifier, locale, contribute }: { identifier?: string; locale: Locale; contribute: boolean }) {
  const t = messages(locale, 'problems')
  const [load] = useState(() => (signal: AbortSignal) =>
    identifier ? readProblem(locale, identifier, signal) : Promise.reject(new CatalogError(404)))
  const { result, retry } = useCatalogRequest(load)
  useEffect(() => {
    // Shared links may arrive before the asynchronous article has mounted.
    const anchor = location.hash.slice(1)
    if (result && 'data' in result && !contribute && (['proofs', 'disproofs', 'statement'].includes(anchor) || /^reference-[1-9]\d*$/.test(anchor))) {
      const heading = document.getElementById(anchor)
      heading?.focus({ preventScroll: true })
      heading?.scrollIntoView()
    }
  }, [result, contribute])
  const back = <a className="catalog-back" href={pageHref(locale, 'problems')}><ArrowLeft size={15} aria-hidden="true" />{t.index}</a>
  if (!result || 'error' in result) {
    const missing = result?.error instanceof CatalogError && result.error.status === 404
    return <main className="catalog-frame catalog-article">
      {back}
      <div className="catalog-message" role={result && !missing ? 'alert' : 'status'}>
        <h1>{!result ? t.loading : missing ? t.missing : t.unavailable}</h1>
        {result && !missing && <button onClick={retry}>{t.retry}</button>}
      </div>
    </main>
  }
  const problem = result.data
  if (contribute) return <ProofContribution key={locale} locale={locale} problem={problem} />
  const formula = problemFormula(problem, problemFormulas)
  const disproof = problem.status === 'disproved'
  const settled = problem.status !== 'unproved'
  const evidence = contributionEvidence(problem)
  const contributeUrl = contributionHref(locale, problem.problemId)
  return <main className="catalog-frame catalog-article">
    {back}
    <header className="problem-title">
      <h1>{problem.title}</h1>
      <ProblemContext literature={problem.literature} locale={locale} status={problem.status} />
      <div className="problem-verdict">
        <Status status={problem.status} text={t[problem.status]} />
        <p>{t[problem.status + 'Explanation']}</p>
      </div>
      {evidence && <div className="problem-actions">
        <a className="catalog-text-link" href={evidence.referenceHref}>{t.claimSource.replace('{number}', String(evidence.referenceNumber))}</a>
        <a className="catalog-text-link" href={evidence.commitHref}>{t.verifiedContribution}<ArrowUpRight size={14} aria-hidden="true" /></a>
      </div>}
      <div className="problem-actions">
        <a className="primary-button" href={settled ? (disproof ? '#disproofs' : '#proofs') : contributeUrl}>
          {settled ? (disproof ? t.viewDisproof : t.viewProof) : t.contributeProof}<ArrowRight size={16} aria-hidden="true" />
        </a>
        {settled && <a className="catalog-text-link" href={contributeUrl}>{t.anotherSolution}</a>}
      </div>
      <div className="problem-metadata">
        <span className="catalog-identifier">{problem.problemId}</span>
        <TagLinks tags={problem.tags} locale={locale} filters={{ status: 'all', q: '', subjects: [], tags: [] }} />
      </div>
    </header>
    <div className="problem-detail-grid">
      <div className="problem-paper">
        <section><h2 id="statement" tabIndex={-1}>{t.statement}</h2><ProblemMath text={problem.statement} /></section>
        {problem.assumptions && <section><h2>{t.assumptions}</h2><ProblemMath text={problem.assumptions} /></section>}
        {formula && <section><h2>{t.formula}</h2><ProblemMath text={String.raw`\[${formula}\]`} wrap /></section>}
        <section>
          <h2><Code2 size={19} aria-hidden="true" />{t.lean}</h2>
          <pre tabIndex={0}><code>{problem.leanStatement}</code></pre>
          <a className="catalog-text-link" href={problem.repository.sourceUrl}>{t.pinnedSource}<ArrowUpRight size={15} aria-hidden="true" /></a>
        </section>
        {(problem.source || problem.references.length > 0) && <section>
          <h2>{t.sources}</h2>
          {problem.source && <p>{problem.source}</p>}
          {problem.references.length > 0 && <ol className="problem-references">
            {problem.references.map((reference, index) => <li key={index} id={'reference-' + (index + 1)} tabIndex={-1}>
              {reference.url ? <a className="catalog-text-link" href={reference.url}>{reference.citation}<ArrowUpRight size={14} aria-hidden="true" /></a> : reference.citation}
              {reference.role && <span>{literatureRoleLabel(reference.role, reference.asOf, t)}</span>}
              {reference.locator && <span>{reference.locator}</span>}
            </li>)}
          </ol>}
        </section>}
      </div>
      <aside className="problem-sidebar">
        {settled && <ProofHistory locale={locale} problem={problem} disproof={disproof} />}
        {disproof && problem.proofs.length > 0 && <ProofHistory locale={locale} problem={problem} />}
        {!disproof && problem.disproofs.length > 0 && <ProofHistory locale={locale} problem={problem} disproof />}
        <section>
          <h2>{t.repositoryHeading}</h2>
          <a className="catalog-text-link" href={problem.repository.url}>{t.repository}<ArrowUpRight size={15} aria-hidden="true" /></a>
          <dl><dt>{t.baseline}</dt><dd><code>{problem.target.baselineSha}</code></dd></dl>
        </section>
      </aside>
    </div>
  </main>
}

function ProofContribution({ locale, problem }: { locale: Locale; problem: ProblemDetail }) {
  const t = messages(locale, 'problems')
  const prompt = contributionPrompt(problem, t)
  const cloneCommands = [
    'git clone YOUR_FORK_URL lean4human-proof',
    'cd lean4human-proof',
    'git remote add upstream ' + problem.repository.url,
    'git fetch upstream',
    'git remote set-head upstream --auto',
    'git switch -c feat/lean-proof upstream/HEAD',
  ].join('\n')
  const promptField = useRef<HTMLTextAreaElement>(null)
  const [copyStatus, setCopyStatus] = useState('')

  async function copyPrompt() {
    try {
      await navigator.clipboard.writeText(prompt)
      setCopyStatus(t.promptCopied)
    } catch {
      promptField.current?.focus()
      promptField.current?.select()
      setCopyStatus(t.promptSelected)
    }
  }

  return <main className="catalog-frame catalog-article">
    <a className="catalog-back" href={problemHref(locale, problem.problemId)}>
      <ArrowLeft size={15} aria-hidden="true" />{t.backToProblem}
    </a>
    <header className="problem-title">
      <h1>{problem.status === 'unproved' ? t.contributeProof : t.anotherSolution}</h1>
      <p className="contribution-problem-name">{problem.title}</p>
      <span className="catalog-identifier">{problem.problemId}</span>
    </header>
    <div className="contribution-grid">
      <section className="contribution-panel" aria-labelledby="agent-heading">
        <h2 id="agent-heading">{t.agentHeading}</h2>
        <p>{t.agentDescription}</p>
        <div className="contribution-copy">
          <button className="primary-button" onClick={() => void copyPrompt()}>
            <Copy size={16} aria-hidden="true" />{t.copyPrompt}
          </button>
          <span role="status">{copyStatus}</span>
        </div>
        <textarea ref={promptField} aria-label={t.agentPrompt} className="contribution-prompt" value={prompt} readOnly rows={12} />
      </section>
      <section className="contribution-panel" aria-labelledby="local-heading">
        <h2 id="local-heading">{t.localHeading}</h2>
        <a className="catalog-text-link" href={problem.repository.url}>
          {t.repository}<ArrowUpRight size={15} aria-hidden="true" />
        </a>
        <ol className="contribution-steps">
          <li>{t.cloneStep}<pre tabIndex={0}><code>{cloneCommands}</code></pre></li>
          <li>{t.solutionStep} <code>{problem.target.proofPath}</code></li>
          <li>{t.pushStep}<pre tabIndex={0}><code>git push -u origin HEAD</code></pre><p>{t.pullRequestStep}</p></li>
        </ol>
      </section>
    </div>
  </main>
}

function ProofHistory({ locale, problem, disproof = false }: { locale: Locale; problem: ProblemDetail; disproof?: boolean }) {
  const t = messages(locale, 'problems')
  const [proofs, setProofs] = useState<Proof[]>(disproof ? problem.disproofs : problem.proofs)
  const [cursor, setCursor] = useState(disproof ? problem.nextDisproofBefore : problem.nextProofBefore)
  const [loading, setLoading] = useState(false)
  const [failed, setFailed] = useState(false)
  const active = useRef<AbortController | null>(null)
  useEffect(() => () => active.current?.abort(), [])
  async function more() {
    if (!cursor || active.current) return
    const request = new AbortController()
    active.current = request
    setLoading(true)
    setFailed(false)
    try {
      const next = await readProblem(locale, problem.problemId, request.signal,
        disproof ? { disproofBefore: cursor } : { proofBefore: cursor })
      if (request.signal.aborted) return
      setProofs(previous => [...previous, ...(disproof ? next.disproofs : next.proofs)])
      setCursor(disproof ? next.nextDisproofBefore : next.nextProofBefore)
    } catch {
      if (!request.signal.aborted) setFailed(true)
    } finally {
      if (!request.signal.aborted) setLoading(false)
      active.current = null
    }
  }
  return <section>
    <h2 id={disproof ? 'disproofs' : 'proofs'} tabIndex={-1}>{disproof ? t.disproofHistory : t.history}</h2>
    <a className="catalog-text-link evidence-return" href="#statement">{t.backToStatement}</a>
    {proofs.length === 0 ? <p>{t.evidenceEmpty}</p> : <ul className="problem-history">
      {proofs.map(proof => <li key={proof.proofSha}>
        {proof.pullRequestUrl && <div className="evidence-pr">
          <a className="catalog-text-link" href={proof.pullRequestUrl}>
            {t.pullRequest}{proof.pullRequestNumber && ' #' + proof.pullRequestNumber}<ArrowUpRight size={14} aria-hidden="true" />
          </a>
          {proof.author && <span>{t.prBy} @{proof.author.login}</span>}
        </div>}
        <a className="catalog-text-link" href={proof.commitUrl} title={proof.proofSha} aria-label={t.commit + ' ' + proof.proofSha}>
          <GitCommitHorizontal size={16} aria-hidden="true" /><code>{proof.proofSha.slice(0, 12)}</code><ArrowUpRight size={14} aria-hidden="true" />
        </a>
        {proof.runUrl && <a className="catalog-text-link evidence-run" href={proof.runUrl}>
          {t.run}{proof.runId && ' ' + proof.runId}{proof.runAttempt && ' · ' + t.attempt.replace('{number}', String(proof.runAttempt))}
          <ArrowUpRight size={14} aria-hidden="true" />
        </a>}
      </li>)}
    </ul>}
    {failed && <p role="alert">{t.unavailable}</p>}
    {cursor && <button className="catalog-more" onClick={() => void more()} disabled={loading}>
      {loading ? t.loading : failed ? t.retry : disproof ? t.moreDisproofs : t.more}
    </button>}
  </section>
}
