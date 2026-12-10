import { useEffect, useId, useRef, useState } from 'react'
import type { KeyboardEvent, ReactNode } from 'react'
import { flushSync } from 'react-dom'
import { ChevronDown } from 'lucide-react'
import { navigationEvent } from './locale'

type MenuName = 'account' | 'language'

export function useHeaderMenus() {
  const [open, select] = useState<MenuName | null>(null)
  return { open, select }
}

export type HeaderMenus = ReturnType<typeof useHeaderMenus>

export function HeaderMenu({ name, menus, className, label, summary, children }: {
  name: MenuName
  menus: HeaderMenus
  className: string
  label: string
  summary: ReactNode
  children: ReactNode
}) {
  const panelId = useId()
  const trigger = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLElement>(null)
  const { open, select } = menus
  const expanded = open === name

  useEffect(() => {
    if (!expanded) return
    function close() { select(null) }
    function outside(event: Event) {
      const path = event.composedPath()
      if (!path.includes(trigger.current!) && !path.includes(panel.current!)) close()
    }
    // Touch browsers may blur the trigger without focusing the tapped link before its click.
    document.addEventListener('focusin', outside)
    document.addEventListener('pointerdown', outside)
    window.addEventListener('popstate', close)
    window.addEventListener('hashchange', close)
    window.addEventListener(navigationEvent, close)
    return () => {
      document.removeEventListener('focusin', outside)
      document.removeEventListener('pointerdown', outside)
      window.removeEventListener('popstate', close)
      window.removeEventListener('hashchange', close)
      window.removeEventListener(navigationEvent, close)
    }
  }, [expanded, select])

  function navigate(event: KeyboardEvent<HTMLDivElement>) {
    if (expanded && event.key === 'Escape') {
      event.preventDefault()
      select(null)
      trigger.current?.focus()
      return
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return
    if (!expanded && (event.key === 'Home' || event.key === 'End')) return
    event.preventDefault()
    // The panel must be visible before focusing its first or last item.
    if (!expanded) flushSync(() => select(name))
    const items = Array.from(panel.current!.querySelectorAll<HTMLElement>('a[href], button:enabled'))
    const index = items.findIndex(item => item === document.activeElement)
    let next = event.key === 'End' ? items.length - 1 : 0
    if (event.key === 'ArrowDown') next = (index + 1) % items.length
    if (event.key === 'ArrowUp') next = index <= 0 ? items.length - 1 : index - 1
    items[next]?.focus()
  }

  return <div className={'header-menu ' + className} onKeyDown={navigate}>
    <button className="header-menu-trigger" type="button" ref={trigger} aria-label={label}
      aria-expanded={expanded} aria-controls={panelId} onClick={() => select(expanded ? null : name)}>
      {summary}
      <ChevronDown className="menu-chevron" size={13} aria-hidden="true" />
    </button>
    <nav className="header-menu-panel" id={panelId} ref={panel} hidden={!expanded} aria-label={label} onClick={event => {
      if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
      if (!(event.target instanceof Element) || !event.target.closest('a[href]')) return
      select(null)
      trigger.current?.focus({ preventScroll: true })
    }}>
      {children}
    </nav>
  </div>
}
