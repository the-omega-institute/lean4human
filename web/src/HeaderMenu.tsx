import { useEffect, useRef } from 'react'
import type { KeyboardEvent, ReactNode } from 'react'
import { ChevronDown } from 'lucide-react'
import { navigationEvent } from './locale'

export function HeaderMenu({ className, label, summary, children, onOpenChange }: {
  className: string
  label: string
  summary: ReactNode
  children: ReactNode
  onOpenChange?: (open: boolean) => void
}) {
  const disclosure = useRef<HTMLDetailsElement>(null)
  const trigger = useRef<HTMLElement>(null)

  useEffect(() => {
    const menu = disclosure.current!
    function close() { menu.open = false }
    function outside(event: Event) {
      if (!event.composedPath().includes(menu)) close()
    }
    document.addEventListener('pointerdown', outside)
    // A WebKit touch can blur the summary before the tapped link receives its click.
    document.addEventListener('focusin', outside)
    window.addEventListener('popstate', close)
    window.addEventListener('hashchange', close)
    window.addEventListener(navigationEvent, close)
    return () => {
      document.removeEventListener('pointerdown', outside)
      document.removeEventListener('focusin', outside)
      window.removeEventListener('popstate', close)
      window.removeEventListener('hashchange', close)
      window.removeEventListener(navigationEvent, close)
    }
  }, [])

  function navigate(event: KeyboardEvent<HTMLDetailsElement>) {
    const menu = event.currentTarget
    if (menu.open && event.key === 'Escape') {
      event.preventDefault()
      menu.open = false
      trigger.current?.focus()
      return
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return
    if (!menu.open && (event.key === 'Home' || event.key === 'End')) return
    event.preventDefault()
    menu.open = true
    const items = Array.from(menu.querySelectorAll<HTMLElement>('a[href], button:enabled'))
    const index = items.findIndex(item => item === document.activeElement)
    let next = event.key === 'End' ? items.length - 1 : 0
    if (event.key === 'ArrowDown') next = (index + 1) % items.length
    if (event.key === 'ArrowUp') next = index <= 0 ? items.length - 1 : index - 1
    items[next]?.focus()
  }

  return <details className={'header-menu ' + className} name="portal-tools" ref={disclosure} onKeyDown={navigate}
    onToggle={event => onOpenChange?.(event.currentTarget.open)}>
    <summary ref={trigger} aria-label={label}>
      {summary}
      <ChevronDown className="menu-chevron" size={13} aria-hidden="true" />
    </summary>
    <nav className="header-menu-panel" aria-label={label} onClick={event => {
      if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
      if (!(event.target instanceof Element) || !event.target.closest('a[href]')) return
      disclosure.current!.open = false
      trigger.current?.focus({ preventScroll: true })
    }}>
      {children}
    </nav>
  </details>
}
