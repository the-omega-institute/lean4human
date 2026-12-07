import {
  BookOpen, Check, CircleCheck, CircleHelp, CircleSlash, Clock3, FileCheck, LibraryBig,
  Lightbulb, Network, NotebookText, Quote, ScanLine, type LucideIcon,
} from 'lucide-react'
import { messages } from './messages'
import type { Locale } from './locale'
import {
  addTagFilter, allProblems, removeTagFilter, sameTag, tagOptions,
  type ProblemFilters, type ProblemTag, type TagCategory, type TagFilter,
} from './problems'

const categoryIcons = {
  status: ScanLine, 'source-status': BookOpen,
  subject: Network, source: NotebookText, form: Quote, collection: LibraryBig,
}
const valueIcons: Record<string, LucideIcon | undefined> = {
  'status.unproved': Clock3, 'status.proved': CircleCheck, 'status.disproved': CircleSlash,
  'source-status.written-result': FileCheck, 'source-status.open-question': Lightbulb,
  'source-status.unknown': CircleHelp,
}

export function CategoryIcon({ category }: { category: TagCategory }) {
  const Icon = categoryIcons[category]
  return <Icon className="catalog-symbol" size={15} aria-hidden="true" />
}

export function TagIcon({ category, tagKey }: { category: TagFilter['category']; tagKey: string }) {
  const Icon = valueIcons[category + '.' + tagKey]
  return Icon ? <Icon className="catalog-symbol" data-tone={tagKey} size={15} aria-hidden="true" /> : null
}

export function ProblemTags({ locale, tags, filters = allProblems }: {
  locale: Locale; tags: ProblemTag[]; filters?: ProblemFilters
}) {
  const copy = messages(locale, 'problems')
  return <ul className="catalog-tags catalog-row-tags" aria-label={copy.tags}>
    {tagOptions(tags, locale).map(({ tag, label }) => {
      const selected = filters.tags.some(filter => sameTag(tag, filter))
      const href = selected ? removeTagFilter(locale, filters, tag) : addTagFilter(locale, filters, tag)
      return <li key={tag.category + ':' + tag.key} title={copy[tag.category]}>
        {href ? <a aria-current={selected ? 'true' : undefined} href={href}>
          <TagIcon category={tag.category} tagKey={tag.key} />{label}{selected && <Check size={13} aria-hidden="true" />}
        </a> : <span><TagIcon category={tag.category} tagKey={tag.key} />{label}</span>}
      </li>
    })}
  </ul>
}
