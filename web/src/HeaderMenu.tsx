import { useEffect } from 'react'
import type { ReactNode } from 'react'
import { Menu, MenuButton, MenuItems } from '@headlessui/react'
import { ChevronDown } from 'lucide-react'
import { navigationEvent } from './locale'

function OpenMenu({ close, onOpenChange }: { close: () => void; onOpenChange?: (open: boolean) => void }) {
  useEffect(() => {
    onOpenChange?.(true)
    window.addEventListener('popstate', close)
    window.addEventListener('hashchange', close)
    window.addEventListener(navigationEvent, close)
    return () => {
      onOpenChange?.(false)
      window.removeEventListener('popstate', close)
      window.removeEventListener('hashchange', close)
      window.removeEventListener(navigationEvent, close)
    }
  }, [close, onOpenChange])
  return null
}

export function HeaderMenu({ className, label, summary, children, onOpenChange }: {
  className: string
  label: string
  summary: ReactNode
  children: ReactNode
  onOpenChange?: (open: boolean) => void
}) {
  return <Menu as="div" className={'header-menu ' + className}>
    {({ open, close }) => <>
      <MenuButton className="header-menu-trigger" aria-label={label}>
        {summary}
        <ChevronDown className="menu-chevron" size={13} aria-hidden="true" />
      </MenuButton>
      <MenuItems modal={false} className="header-menu-panel">{children}</MenuItems>
      {open && <OpenMenu close={close} onOpenChange={onOpenChange} />}
    </>}
  </Menu>
}
