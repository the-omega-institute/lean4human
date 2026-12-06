import { tagAnnotation } from './browserPolicy.ts'
import { messages } from './messages'
import type { Locale } from './locale'
import {
  addTagFilter, allProblems, contributionHeading, removeTagFilter, sameTag, tagOptions,
  type Literature, type ProblemFilters, type ProblemTag, type ProofStatus,
} from './problems'

export function ProblemContext({ locale, literature, status }: { locale: Locale; literature?: Literature; status: ProofStatus }) {
  const heading = contributionHeading(literature, status, messages(locale, 'problems'))
  if (!heading) return null
  return <span className="problem-context">
    <span className="problem-contribution">{heading}</span>
    <span className="problem-scope">{literature?.contribution?.explanation}</span>
  </span>
}

export function ProblemTags({ locale, tags, literature, filters = allProblems }: {
  locale: Locale; tags: ProblemTag[]; literature?: Literature; filters?: ProblemFilters
}) {
  const copy = messages(locale, 'problems')
  return <ul className="catalog-tags catalog-row-tags" aria-label={copy.tags}>
    {tagOptions(tags, locale).map(({ tag, label }) => {
      const selected = filters.tags.some(filter => sameTag(tag, filter))
      const href = selected ? removeTagFilter(locale, filters, tag) : addTagFilter(locale, filters, tag)
      let text = label
      const annotation = tagAnnotation(tag.category === 'background',
        tag.key === 'open-as-of' && Boolean(literature?.openAsOf), tag.key === 'original-conjecture', literature?.roles.length === 1)
      if (annotation === 'date') text += ' · ' + literature?.openAsOf
      if (annotation === 'unknown') text += ' · ' + copy.laterStatusUnknown
      return <li key={tag.category + ':' + tag.key} title={copy[tag.category]}>
        {href ? <a aria-current={selected ? 'true' : undefined} href={href}>{text}</a> : <span>{text}</span>}
      </li>
    })}
  </ul>
}
