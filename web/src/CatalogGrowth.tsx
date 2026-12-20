import { useId, useMemo, useState, type ReactNode } from 'react'
import { ChevronLeft, ChevronRight } from 'lucide-react'
import type { Locale } from './locale'
import { messages } from './messages'
import type { CatalogGrowthPoint } from './problems'
import { dailyKeys, dayPosition, growthPath, growthScale, trendChange, trendKeys } from './catalogGrowthModel'
import './catalogGrowth.css'

const modes = ['growthTrend', 'growthDaily', 'growthCurrent'] as const

function plotModel(days: CatalogGrowthPoint[], daily: boolean) {
  const keys = daily ? dailyKeys : trendKeys
  let peak = 0
  for (const day of days) {
    for (const key of keys) peak = Math.max(peak, day[key])
  }
  const { top, ticks } = growthScale(peak)
  const lines = daily ? [] : trendKeys.map(key => ({
    key, path: growthPath(days.map(day => day[key]), top),
  }))
  return { keys, top, ticks, lines }
}

export function CatalogGrowth({ days, locale, children }: {
  days: CatalogGrowthPoint[]; locale: Locale; children: ReactNode
}) {
  const id = useId()
  const copy = messages(locale, 'home')
  const [mode, setMode] = useState<typeof modes[number]>('growthTrend')
  const [selection, select] = useState<number>()
  const daily = mode === 'growthDaily'
  const last = days.length - 1
  const index = Math.min(selection ?? last, last)
  const day = days[index]
  const changes = trendChange(day, days[index - 1])
  const { keys, top, ticks, lines } = useMemo(() => plotModel(days, daily), [days, daily])
  const number = new Intl.NumberFormat(locale)
  const delta = new Intl.NumberFormat(locale, { signDisplay: 'exceptZero' })
  const date = new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeZone: 'UTC' })
  const short = new Intl.DateTimeFormat(locale, { month: 'numeric', day: 'numeric', timeZone: 'UTC' })
  const x = (i: number) => dayPosition(i, days.length) * 100 + '%'
  const y = (value: number) => 100 * value / top + '%'
  const selectedDate = date.format(new Date(day.date))
  const labels = {
    provedProblems: copy.growthProved, unprovedProblems: copy.growthPending, disprovedProblems: copy.growthDisproved,
    firstSolutions: copy.growthFirst, publishedProblems: copy.growthPublished,
  }
  const readout = keys.map(key => {
    const change = key === 'publishedProblems' || key === 'firstSolutions' ? undefined : changes?.[key]
    return <span key={key} data-series={key}>
      <i aria-hidden="true" />{labels[key]} <strong>{number.format(day[key])}</strong>
      {change !== undefined && <small>{change === 0 ? '±0' : delta.format(change)}</small>}
    </span>
  })
  const tickCount = Math.min(7, days.length)
  return <div className="catalog-growth">
    <div className="growth-header">
      <h3>{copy.growthTitle}</h3>
      <div className="growth-modes" role="group" aria-label={copy.growthView}>
        {modes.map(key => <label key={key}>
          <input type="radio" name={id} checked={key === mode} onChange={() => setMode(key)} />
          {copy[key]}
        </label>)}
      </div>
    </div>
    {mode === 'growthCurrent' ? children : <div className="growth-history">
      <div className="growth-values">
        <time dateTime={day.date}>{selectedDate} UTC</time>
        {readout}
      </div>
      <div className="growth-plot">
        <div className="growth-drawing" aria-hidden="true">
          {ticks.map(tick => <span className="growth-grid" key={tick} style={{ bottom: y(tick) }}>
            <span>{number.format(tick)}</span>
          </span>)}
          {daily ? <div className="growth-columns">
            {days.map(point => <div key={point.date}>
              {dailyKeys.map(key => <i key={key} data-series={key} style={{ height: y(point[key]) }} />)}
            </div>)}
          </div> : <svg viewBox="0 0 1000 240" preserveAspectRatio="none">
            {lines.map(({ key, path }) => <g key={key} data-series={key}>
              <path id={id + key} d={path} />
              <use href={'#' + id + key} y={3} opacity=".23" />
              <use href={'#' + id + key} y={5} opacity=".15" />
              <use href={'#' + id + key} y={7} opacity=".09" />
              <use href={'#' + id + key} y={9} opacity=".04" />
            </g>)}
          </svg>}
          <div className="growth-cursor" style={{ left: x(index) }}>
            {!daily && trendKeys.map((key, i) => {
              const ties = trendKeys.slice(i + 1).filter(other => day[other] === day[key]).length
              const size = 9 + 6 * ties
              return <i key={key} data-series={key} style={{ bottom: y(day[key]), width: size, height: size }} />
            })}
          </div>
          {Array.from({ length: tickCount }, (_, i) => {
            const position = tickCount === 1 ? 0 : Math.round(i * last / (tickCount - 1))
            const narrow = i === 0 || i === tickCount - 1 || i === Math.floor(tickCount / 2)
            return <span className="growth-date" data-wide={!narrow || undefined} key={position} style={{ left: x(position) }}>
              {short.format(new Date(days[position].date))}
            </span>
          })}
        </div>
        <input className="growth-slider" type="range" min={0} max={last} step={1} value={index}
          aria-label={copy.growthDay} aria-valuetext={selectedDate + ' UTC'} disabled={!last}
          style={{ paddingInline: x(0) }}
          onChange={event => select(event.currentTarget.valueAsNumber)} />
      </div>
      <div className="growth-readout">
        <div className="growth-step">
          <button type="button" disabled={index === 0} aria-label={copy.growthPrevious} title={copy.growthPrevious}
            onClick={() => select(index - 1)}><ChevronLeft size={18} aria-hidden="true" /></button>
          <time dateTime={day.date}>{selectedDate}</time>
          <button type="button" disabled={index === last} aria-label={copy.growthNext} title={copy.growthNext}
            onClick={() => select(index + 1)}><ChevronRight size={18} aria-hidden="true" /></button>
        </div>
        <div className="growth-facts" role="status" aria-atomic="true">
          <span className="growth-spoken">{selectedDate} UTC {readout}</span>
          <span>{copy.growthTotal} <b>{number.format(day.totalProblems)}</b></span>
          {!daily && dailyKeys.map(key => <span key={key}>{labels[key]} <b>{number.format(day[key])}</b></span>)}
          {!daily && !changes && <span>{copy.growthOpening}</span>}
        </div>
      </div>
      <details className="growth-source">
        <summary>{copy.growthMethod}</summary>
        <p>{copy.growthBasis}</p>
        <p>{copy.growthDefinitions}</p>
      </details>
    </div>}
  </div>
}
