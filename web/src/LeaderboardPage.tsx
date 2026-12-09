import { useEffect, useRef, useState } from 'react'
import { watchLeaderboard, type LeaderboardState } from './leaderboard'
import { pageHref, type Locale } from './locale'
import { problemHref } from './problems'
import { messages } from './messages'
import './leaderboard.css'

export function LeaderboardPage({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'leaderboard')
  const [{ snapshot, status }, setState] = useState<LeaderboardState>({ snapshot: null, status: 'loading' })
  const board = useRef<ReturnType<typeof watchLeaderboard> | null>(null)
  useEffect(() => {
    const view = watchLeaderboard(setState)
    board.current = view
    return () => {
      view.stop()
      board.current = null
    }
  }, [])

  const number = new Intl.NumberFormat(locale)
  const date = new Intl.DateTimeFormat(locale, {
    year: 'numeric', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit', timeZoneName: 'short',
  })
  return <main className="shell leaderboard" aria-labelledby="leaderboard-heading">
    <header className="leaderboard-heading">
      <h1 id="leaderboard-heading" tabIndex={-1}>{copy.title}</h1>
      <p>{copy.scoring}</p>
      <nav className="leaderboard-participate" aria-label={copy.participate}>
        <a href={pageHref(locale, 'problems')}>{copy.solve}</a>
        <a href={pageHref(locale, 'papers')}>{copy.review}</a>
      </nav>
    </header>
    <div className="leaderboard-time">
      <span>{copy.schedule}</span>
      {snapshot && <span>{copy.updated} <time dateTime={snapshot.updatedAt}>{date.format(new Date(snapshot.updatedAt))}</time></span>}
    </div>
    {status === 'delayed' && <p className="leaderboard-status" role="status">{copy.delayed}</p>}
    {status === 'error' && <div className="leaderboard-status">
      <p role="status">{snapshot ? copy.stale : copy.unavailable}</p>
      <button className="secondary-button" onClick={() => void board.current?.refresh()}>{copy.retry}</button>
    </div>}
    {snapshot && <div className="leaderboard-rankings">
      {(['formalizations', 'openResolutions'] as const).map(category => {
        const rows = snapshot[category]
        const heading = 'ranking-' + category
        return <section key={category} aria-labelledby={heading}>
          <h2 id={heading}>{copy[category]}</h2>
          {rows.length === 0 ? <p className="leaderboard-empty">{copy.empty}</p> : <table aria-labelledby={heading}>
            <thead><tr>
              <th scope="col">{copy.rank}</th>
              <th scope="col">{copy.contributor}</th>
              <th scope="col">{copy.count}</th>
            </tr></thead>
            <tbody>{rows.map((entry, index) => <tr key={entry.githubId}>
              <td>{number.format(index + 1)}</td>
              <th scope="row">
                @{entry.login}
                {entry.representative && <a className="leaderboard-evidence"
                  href={problemHref(locale, entry.representative.problemId)}>
                  {entry.representative.verdict === 'proved' ? copy.acceptedProof : copy.acceptedDisproof}
                  <span>{entry.representative.problemId}</span>
                </a>}
              </th>
              <td>{number.format(entry.count)}</td>
            </tr>)}</tbody>
          </table>}
        </section>
      })}
    </div>}
    {!snapshot && status === 'loading' && <p className="leaderboard-status" role="status">{copy.loading}</p>}
  </main>
}
