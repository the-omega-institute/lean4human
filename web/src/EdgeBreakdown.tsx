import { countText, edgeParts, edgeSummaryText, edgeTotal, graphKinds } from './knowledgeEdges'
import type { Locale } from './locale'
import { messages } from './messages'
import type { EdgeCounts } from './papers'
import './edgeBreakdown.css'

// The knowledge edges one round or work charted, as a four-segment bar with its
// sentence ("14 verified knowledge edges: …") or as one pill per nonzero kind.
export function EdgeBreakdown({ counts, locale, variant = 'summary', id }: {
  counts: EdgeCounts
  locale: Locale
  variant?: 'summary' | 'pills'
  id?: string
}) {
  const copy = messages(locale, 'knowledgeEdges')
  const total = edgeTotal(counts)
  if (variant === 'pills') {
    if (total === 0) return null
    return <ul id={id} className="edge-pills" aria-label={copy.edgesLabel}>
      {edgeParts(counts).map(([kind, count]) => <li key={kind} data-edge={kind}>
        {countText(copy, 'edgeCount-' + kind, locale, count)}
      </li>)}
    </ul>
  }
  return <div id={id} className="edge-breakdown">
    {total > 0 && <span className="edge-bar" aria-hidden="true">
      {graphKinds.filter(kind => counts[kind] > 0).map(kind =>
        <span key={kind} data-edge={kind} style={{ flexGrow: counts[kind] }} />)}
    </span>}
    <span className="edge-summary">{edgeSummaryText(counts, locale, copy)}</span>
  </div>
}
