export function bylineOrcid(raw: string) {
  const id = raw.trim().replace(/^https:\/\/orcid\.org\//, '')
  if (!/^(?:\d{15}|(?:\d{4}-){3}\d{3})[\dXx]$/.test(id)) return null
  const digits = id.replaceAll('-', '').toUpperCase()
  // ORCID uses ISO 7064 MOD 11-2, with X representing a check digit of ten.
  let state = 0
  for (const digit of digits.slice(0, 15)) state = ((state + Number(digit)) * 2) % 11
  if (digits[15] !== '0123456789X'[(12 - state) % 11]) return null
  return digits.replace(/(.{4})(.{4})(.{4})(.{4})/, '$1-$2-$3-$4')
}

type CitationData = {
  title?: string | null
  authors?: { name: string }[] | null
  journal?: string | null
  submittedDate?: string | null
  doi?: string | null
  recordUrl?: string
  evidenceUrl?: string | null
  version?: number
  publisher?: string
}

// Only use author-supplied, edition-specific fields. A catalogue label can include an entire citation.
export function referenceText(data: CitationData, fallback: string, source?: string | null) {
  const authors = data.authors?.map(a => a.name) ?? []
  const date = data.submittedDate
  const url = data.recordUrl || data.evidenceUrl || source
  const plain = [data.title && authors.join(', '), data.title || fallback,
    data.journal, data.version && 'v' + data.version, data.publisher, date,
    data.doi && (data.recordUrl ? 'DOI ' : 'https://doi.org/') + data.doi, url]
    .filter((part): part is string => Boolean(part))
    .map((part, i, parts) => i === parts.length - 1 || /[.!?。！？]$/u.test(part) ? part : part + '.')
    .join(' ')
  if (!data.title || !authors.length) return { plain }
  const escape = (s: string) => s.replace(/\s+/gu,' ').replace(/[\\{}&%#$~_^]/gu, c =>
    ({'\\':'\\textbackslash{}','~':'\\textasciitilde{}','^':'\\textasciicircum{}'}[c] ?? '\\' + c))
  const fields = [
    ['title', data.title], ['journal', data.journal], ['year', date?.slice(0,4)],
    ['version', data.version?.toString()], ['publisher', data.publisher], ['doi', data.doi], ['url', url],
  ].flatMap(([key,v]) => v ? ['  '+key+' = {'+escape(v)+'}'] : [])
  // Double braces preserve the exact spelling and order of individual names.
  fields.unshift('  author = {'+authors.map(name => '{'+escape(name)+'}').join(' and ')+'}')
  const refKey = [authors[0], date?.slice(0,4), data.doi || data.title].join('_').normalize('NFKD')
    .replace(/[^A-Za-z0-9_-]/g,'').slice(0,90)
  return { plain, bibtex: '@'+(data.journal?'article':'misc')+'{'+refKey+',\n'+fields.join(',\n')+'\n}' }
}
