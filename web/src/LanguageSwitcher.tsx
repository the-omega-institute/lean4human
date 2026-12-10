import { Check, Globe2 } from 'lucide-react'
import { MenuItem } from '@headlessui/react'
import { HeaderMenu } from './HeaderMenu'
import { languageLocation, locales } from './locale'
import type { Locale } from './locale'

export function LanguageSwitcher({ locale, label, onSelect }: {
  locale: Locale
  label: string
  onSelect: (code: Locale) => void
}) {
  const selected = locales.find(item => item.code === locale)
  const currentUrl = new URL(location.href)

  return <HeaderMenu className="language-selector" label={[label, selected?.label].join(', ')} summary={<>
    <Globe2 size={16} aria-hidden="true" />
    <span className="language-name" lang={locale}>{selected?.label}</span>
  </>}>
    <div className="language-heading" aria-hidden="true">{label}</div>
    {locales.map(({ code, label: nativeName }) =>
      <MenuItem key={code}>{({ close }) => <a href={languageLocation(currentUrl, code)} hrefLang={code} lang={code}
        aria-current={code === locale ? 'true' : undefined}
        onClick={event => {
          if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) return
          event.preventDefault()
          close()
          onSelect(code)
        }}>
        <span>{nativeName}</span>
        {code === locale && <Check size={16} strokeWidth={2} aria-hidden="true" />}
      </a>}</MenuItem>)}
  </HeaderMenu>
}
