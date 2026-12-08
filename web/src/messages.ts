import { defaultLocale } from './locale'
import type { Locale } from './locale'

type Catalog = Record<string, string>

const catalogs = import.meta.glob<Catalog>(['./messages/*/*.json', '!./messages/*/papers.json'], { eager: true, import: 'default' })

export function messages(locale: Locale, feature: string): Catalog {
  const fallback = catalogs['./messages/' + defaultLocale + '/' + feature + '.json']
  if (!fallback) throw new Error('Missing default message catalog for ' + feature)
  return { ...fallback, ...catalogs['./messages/' + locale + '/' + feature + '.json'] }
}

export function oauthSetupHref(locale: Locale): string {
  const file = locale === defaultLocale ? 'oauth.md' : 'oauth.' + locale + '.md'
  return import.meta.env.VITE_SOURCE_URL + '/blob/HEAD/api/' + file
}
