import { useRef, useState } from 'react'
import { Check, Copy } from 'lucide-react'
import { agentSkillsRepository } from './agentPrompt'
import type { Locale } from './locale'
import { messages } from './messages'
import './agentQuickstart.css'

export function SkillInvocation({ locale, prompt: invocation, label, skillLink }: {
  locale: Locale; prompt: string; label: string; skillLink?: { href: string; label: string }
}) {
  const copy = messages(locale, 'home')
  const source = skillLink?.href ?? agentSkillsRepository
  const skill = invocation.split(/\s/, 1)[0].slice(1)
  const install = copy.agentInstallHint.replace('{skill}', skill).replace('{source}', source)
  const prompt = invocation + '\n' + install
  const field = useRef<HTMLElement>(null)
  const [feedback, setFeedback] = useState<{ prompt: string; result: 'copied' | 'selected' }>()
  const result = feedback?.prompt === prompt ? feedback.result : undefined

  async function copyPrompt() {
    const element = field.current
    try {
      await navigator.clipboard.writeText(prompt)
      setFeedback({ prompt, result: 'copied' })
    } catch {
      if (!element || element.textContent !== prompt) return
      element.focus()
      const range = document.createRange()
      range.selectNodeContents(element)
      const selection = window.getSelection()
      selection?.removeAllRanges()
      selection?.addRange(range)
      setFeedback({ prompt, result: 'selected' })
    }
  }

  return <div className="skill-invocation">
    <pre aria-label={label}><code ref={field} tabIndex={0}>{prompt}</code></pre>
    <div className="skill-invocation-actions">
      <button type="button" className="primary-button" aria-label={copy.agentCopy + ' · ' + label} onClick={() => void copyPrompt()}>
        {result === 'copied' ? <Check size={16} aria-hidden="true" /> : <Copy size={16} aria-hidden="true" />}{copy.agentCopy}
      </button>
      <a href={source}>{skillLink?.label ?? copy.agentInstall}</a>
      <span role="status">{result === 'copied' ? copy.agentCopied : result === 'selected' ? copy.agentSelected : ''}</span>
    </div>
  </div>
}
