import { useEffect, useRef } from 'react'
import { bareDisplayLine, mathRenderSource } from './mathSource'
import './mathText.css'

const delimiters = [
  { left: '$$', right: '$$', display: true },
  { left: '\\[', right: '\\]', display: true },
  { left: '$', right: '$', display: false },
  { left: '\\(', right: '\\)', display: false },
]

export function MathText({ text, wrap = false, bare = false, sourceLines = false }: {
  text: string; wrap?: boolean; bare?: boolean; sourceLines?: boolean
}) {
  const paragraph = useRef<HTMLParagraphElement>(null)
  useEffect(() => {
    const element = paragraph.current
    const source = mathRenderSource(text, bare)
    const hasDisplayLines = sourceLines && text.split('\n').some(bareDisplayLine)
    if (!element || (source === null && !hasDisplayLines)) return

    let active = true
    void Promise.all([
      import('katex/contrib/auto-render'),
      import('katex/dist/katex.min.css'),
    ]).then(([{ default: renderMath }]) => {
      if (!active) return
      // A parse error leaves the verbatim source on screen, including quotes without delimiters.
      const rendered = element.ownerDocument.createElement('span')
      rendered.textContent = source ?? text
      renderMath(rendered, {
        delimiters,
        trust: false,
        // Keep the mathematical line breaks and let narrow screens wrap within each line.
        preProcess: wrap
          ? math => math.replaceAll('\\left(', '\\bigl(').replaceAll('\\right)', '\\bigr)')
            .replaceAll('\n', '\\newline\\quad ')
          : undefined,
        strict: wrap ? code => code === 'newLineInDisplayMode' ? 'ignore' : 'warn' : undefined,
      })
      if (hasDisplayLines) {
        // Delimited math has already been rendered. Only examine whole lines in the remaining text.
        for (const node of Array.from(rendered.childNodes)) {
          if (node.nodeType !== Node.TEXT_NODE) continue
          const value = node.textContent ?? ''
          // Auto-render returns a failed delimited expression as a single verbatim text node.
          if (delimiters.some(({ left, right }) => value.startsWith(left) && value.endsWith(right))) continue
          const lines = value.split('\n')
          const fragment = element.ownerDocument.createDocumentFragment()
          lines.forEach((line, index) => {
            if (index) fragment.append('\n')
            const wholeLine = (index > 0 || !node.previousSibling)
              && (index < lines.length - 1 || !node.nextSibling)
            if (wholeLine && bareDisplayLine(line)) {
              const span = element.ownerDocument.createElement('span')
              span.textContent = '\\[' + line + '\\]'
              renderMath(span, { delimiters: [{ left: '\\[', right: '\\]', display: true }], trust: false })
              if (span.querySelector('.katex')) {
                fragment.append(span)
                return
              }
            }
            fragment.append(line)
          })
          node.replaceWith(fragment)
        }
      }
      if (rendered.querySelector('.katex')) element.replaceChildren(...Array.from(rendered.childNodes))
    }).catch(() => { /* The original text remains visible if rendering or asset loading fails. */ })
    return () => { active = false }
  }, [text, wrap, bare, sourceLines])

  // KaTeX updates this paragraph's descendants. Replace the node if its input changes.
  const className = wrap ? 'problem-math problem-math--wrap' : 'problem-math'
  return <p key={String(wrap) + String(bare) + String(sourceLines) + text} className={className} ref={paragraph}>{text}</p>
}
