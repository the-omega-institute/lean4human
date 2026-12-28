import { messages } from './messages'
import type { Locale } from './locale'

export function PublicationHelp({ locale, account = false }: { locale: Locale; account?: boolean }) {
  const copy = messages(locale, 'account')
  return <details className="publication-help">
    <summary>{copy.publicationHelp}</summary>
    <p>{copy.publicationRevise} <code translate="no">paper/note.tex</code>{locale === 'zh' ? '。' : '.'}</p>
    {account && <p>{copy.publicationWithdrawAccount} <code translate="no">withdrawZenodoEdition</code></p>}
    <p>{copy.publicationWithdraw}</p>
    <code translate="no">/lean4human withdraw-doi</code>
    <p>{copy.publicationContact} <a href="#contact-email">{copy.publicationEmail}</a></p>
  </details>
}
