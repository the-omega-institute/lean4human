import type { ReactNode } from 'react'
import { ArrowUpRight, BookOpen, GalleryHorizontalEnd, GitBranch, Network, Orbit, Radio } from 'lucide-react'
import type { Locale } from './locale'
import { MathObservatory3D } from './MathObservatory3D'
import { messages } from './messages'
import './about.css'

export const liveHref = 'https://live.trureturing.org/'

const projects = [
  { key: 'atlas', href: 'https://www.trureturing.org/', icon: Network },
  { key: 'books', href: 'https://books.trureturing.org/', icon: BookOpen },
  { key: 'live', href: liveHref, icon: Radio },
  { key: 'omegart', href: 'https://omeg.art/', icon: GalleryHorizontalEnd },
  { key: 'chrono', href: 'https://chrono-ai.fun/', icon: Orbit },
  { key: 'github', href: 'https://github.com/the-omega-institute/', icon: GitBranch },
]

export function AboutPage({ locale, contacts }: { locale: Locale; contacts: ReactNode }) {
  const t = messages(locale, 'about')
  return <main className="shell about-page">
    <header className="about-hero">
      <MathObservatory3D className="hero-backdrop-3d" />
      <div className="about-introduction">
        <h1 id="about-heading" tabIndex={-1}>{t.title}</h1>
        <p>{t.intro}</p>
        <p>{t.process}</p>
        {contacts}
      </div>
    </header>
    <section aria-labelledby="about-projects">
      <h2 id="about-projects">{t.projects}</h2>
      <ul className="about-links">
        {projects.map(({ key, href, icon: Icon }) => <li key={key}>
          <a href={href} target="_blank" rel="noreferrer" aria-describedby="new-tab">
            <Icon size={21} aria-hidden="true" />
            <strong>{t[key]} <ArrowUpRight size={18} aria-hidden="true" /></strong>
            <span>{t[key + 'Description']}</span>
          </a>
        </li>)}
      </ul>
    </section>
  </main>
}
