import { BookOpen } from 'lucide-react'
import { messages } from './messages'
import type { Locale } from './locale'
import { contributionHeading, literatureBackground, type Literature, type ProofStatus } from './problems'

export function ProblemContext({ locale, literature, status }: { locale: Locale; literature?: Literature; status: ProofStatus }) {
  const copy = messages(locale, 'problems')
  const heading = contributionHeading(literature, status, copy)
  return <span className="problem-context">
    {heading && <span className="problem-contribution">{heading}</span>}
    {heading && <span className="problem-scope">{literature?.contribution?.explanation}</span>}
    <span className="problem-literature">
      <BookOpen size={13} aria-hidden="true" />{literatureBackground(literature, copy)}
    </span>
  </span>
}
