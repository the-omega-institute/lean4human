import { useEffect, useRef, useState } from 'react'
import { watchLeaderboard, type LeaderboardState } from './leaderboard'
import type { Locale } from './locale'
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
      <p>{copy.classification}</p>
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
    {snapshot && snapshot.entries.length > 0 && <div className="leaderboard-scroll"
      role="region" aria-labelledby="leaderboard-heading" tabIndex={0}>
      <table aria-labelledby="leaderboard-heading">
        <thead><tr>
          <th scope="col">{copy.rank}</th>
          <th scope="col">{copy.contributor}</th>
          <th scope="col">{copy.count}</th>
          <th scope="col">{copy.formalizations}</th>
          <th scope="col">{copy.openResolutions}</th>
          <th scope="col">{copy.otherSolutions}</th>
        </tr></thead>
        <tbody>{snapshot.entries.map((entry, index) => <tr key={entry.githubId}>
          <td>{number.format(index + 1)}</td>
          <th scope="row">{entry.login}</th>
          <td className="leaderboard-total">{number.format(entry.acceptedSolutions)}</td>
          {'formalizations' in entry ? <>
            <td>{number.format(entry.formalizations)}</td>
            <td>{number.format(entry.openResolutions)}</td>
            <td>{number.format(entry.otherSolutions)}</td>
          </> : <td colSpan={3}>{copy.breakdownUnavailable}</td>}
        </tr>)}</tbody>
      </table>
    </div>}
    {snapshot?.entries.length === 0 && <p className="leaderboard-status" role="status">{copy.empty}</p>}
    {!snapshot && status === 'loading' && <p className="leaderboard-status" role="status">{copy.loading}</p>}
  </main>
}
