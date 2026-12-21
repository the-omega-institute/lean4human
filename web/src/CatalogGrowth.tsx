import { useId, useMemo, useState, type ReactNode } from 'react'
import { ChevronLeft, ChevronRight } from 'lucide-react'
import type { Locale } from './locale'
import { messages } from './messages'
import type { CatalogGrowthPoint } from './problems'
import { dailyKeys, dayPosition, growthAreaPath, growthPath, growthScale, overlapsEarlierTrend, trendChange, trendKeys } from './catalogGrowthModel'
import './catalogGrowth.css'

const modes = ['growthTrend', 'growthDaily', 'growthCurrent'] as const
type GrowthView = typeof modes[number]

function plotModel(days: CatalogGrowthPoint[], daily: boolean) {
  const keys = daily ? dailyKeys : trendKeys
  let minimum = daily ? 0 : Infinity
  let peak = 0
  for (const day of days) {
    for (const key of keys) {
      minimum = Math.min(minimum, day[key])
      peak = Math.max(peak, day[key])
    }
  }
  const scale = growthScale(minimum, peak)
  const lines = daily ? [] : trendKeys.map(key => {
    const path = growthPath(days.map(day => day[key]), scale)
    return { key, path, areaPath: growthAreaPath(path, days.length), overlap: overlapsEarlierTrend(days, key, scale.span) }
  })
  return { keys, scale, lines }
}

export function CatalogGrowth({ days, locale, children, preview, initialView }: {
  days: CatalogGrowthPoint[]; locale: Locale; children: ReactNode; preview: boolean; initialView: GrowthView
}) {
  const id = useId()
  const copy = messages(locale, 'home')
  const [view, setMode] = useState(initialView)
  const mode = preview ? 'growthTrend' : view
  const [selection, select] = useState<string>()
  const plot = useMemo(() => mode === 'growthCurrent' ? null : plotModel(days, mode === 'growthDaily'), [days, mode])
  const header = !preview && <div className="growth-header">
    <h3>{copy.growthTitle}</h3>
    <div className="growth-modes" role="group" aria-label={copy.growthView}>
      {modes.map(key => <label key={key}>
        <input type="radio" name={id} checked={key === mode} onChange={() => setMode(key)} />
        {copy[key]}
      </label>)}
    </div>
  </div>
  if (!plot) return <div className="catalog-growth">{header}{children}</div>

  const daily = mode === 'growthDaily'
  const last = days.length - 1
  const offset = selection ? Math.round((Date.parse(selection) - Date.parse(days[0].date)) / 86_400_000) : last
  const index = preview || offset < 0 || offset > last ? last : offset
  const day = days[index]
  const changes = trendChange(day, days[index - 1])
  const { keys, scale, lines } = plot
  const number = new Intl.NumberFormat(locale)
  const delta = new Intl.NumberFormat(locale, { signDisplay: 'exceptZero' })
  const date = new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeZone: 'UTC' })
  const short = new Intl.DateTimeFormat(locale, { month: 'numeric', day: 'numeric', timeZone: 'UTC' })
  const x = (i: number) => dayPosition(i, days.length) * 100 + '%'
  const y = (value: number) => 100 * scale.level(value) + '%'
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
    {header}
    <div className="growth-history">
      {!preview && <div className="growth-values">
        <time dateTime={day.date}>{selectedDate} UTC</time>
        {readout}
      </div>}
      <div className="growth-plot">
        <div className="growth-drawing" aria-hidden="true">
          {scale.ticks.map(tick => <span className="growth-grid" key={tick} style={{ bottom: y(tick) }}>
            <span>{number.format(tick)}</span>
          </span>)}
          {daily ? <div className="growth-columns">
            {days.map(point => <div key={point.date}>
              {dailyKeys.map(key => <i key={key} data-series={key} style={{ height: y(point[key]) }} />)}
            </div>)}
          </div> : <svg viewBox="0 0 1000 240" preserveAspectRatio="none">
            <defs>
              {/* A horizontal path has no bounding-box height. Use plot units for the blur. */}
              <filter id={id + 'Wash'} filterUnits="userSpaceOnUse" x="-50" y="-50" width="1100" height="340">
                <feGaussianBlur stdDeviation="12" />
              </filter>
              <filter id={id + 'Light'} filterUnits="userSpaceOnUse" x="-20" y="-20" width="1040" height="280">
                <feGaussianBlur stdDeviation="3" />
              </filter>
              {lines.map(({ key, path }) => <path key={key} id={id + key} d={path} />)}
              {lines.map(({ key, areaPath }) => <clipPath key={key} id={id + key + 'Area'}>
                <path d={areaPath} />
              </clipPath>)}
            </defs>
            {lines.map(({ key }) => <g key={key} data-series={key} clipPath={'url(#' + id + key + 'Area)'}>
              <use href={'#' + id + key} strokeWidth={34} opacity={.37} filter={'url(#' + id + 'Wash)'} />
              <use href={'#' + id + key} strokeWidth={7} opacity={.42} filter={'url(#' + id + 'Light)'} />
            </g>)}
            {lines.map(({ key }) => <use key={key} href={'#' + id + key} className="growth-outline" />)}
            {lines.map(({ key, overlap }) => <use key={key} href={'#' + id + key} data-series={key}
              className="growth-highlight" strokeDasharray={overlap ? '8 12' : undefined} />)}
          </svg>}
          {!daily && (index === last ? [last] : [last, index]).map(position =>
            <div key={position} className={position === last ? 'growth-tip' : 'growth-cursor'} style={{ left: x(position) }}>
              {trendKeys.map((key, i) => {
                const point = days[position]
                const ties = trendKeys.slice(i + 1).filter(other => Math.abs(point[other] - point[key]) / scale.span < .02).length
                const size = (position === last ? 7 : 10) + 6 * ties
                return <i key={key} data-series={key} style={{ bottom: y(point[key]), width: size, height: size }} />
              })}
            </div>)}
          {daily && <div className="growth-cursor" style={{ left: x(index) }} />}
          {Array.from({ length: tickCount }, (_, i) => {
            const position = tickCount === 1 ? 0 : Math.round(i * last / (tickCount - 1))
            const narrow = i === 0 || i === tickCount - 1 || i === Math.floor(tickCount / 2)
            return <span className="growth-date" data-wide={!narrow || undefined} key={position} style={{ left: x(position) }}>
              {short.format(new Date(days[position].date))}
            </span>
          })}
        </div>
        {!preview && <input className="growth-slider" type="range" min={0} max={last} step={1} value={index}
          aria-label={copy.growthDay} aria-valuetext={selectedDate + ' UTC'} disabled={!last}
          style={{ paddingInline: x(0) }}
          onChange={event => select(days[event.currentTarget.valueAsNumber].date)} />}
      </div>
      {!preview && <div className="growth-readout">
        <div className="growth-step">
          <button type="button" disabled={index === 0} aria-label={copy.growthPrevious} title={copy.growthPrevious}
            onClick={() => select(days[index - 1].date)}><ChevronLeft size={18} aria-hidden="true" /></button>
          <time dateTime={day.date}>{selectedDate}</time>
          <button type="button" disabled={index === last} aria-label={copy.growthNext} title={copy.growthNext}
            onClick={() => select(days[index + 1].date)}><ChevronRight size={18} aria-hidden="true" /></button>
        </div>
        <div className="growth-facts" role="status" aria-atomic="true">
          <span className="growth-spoken">{selectedDate} UTC {readout}</span>
          <span>{copy.growthTotal} <b>{number.format(day.totalProblems)}</b></span>
          {!daily && dailyKeys.map(key => <span key={key}>{labels[key]} <b>{number.format(day[key])}</b></span>)}
          {!daily && !changes && <span>{copy.growthOpening}</span>}
        </div>
      </div>}
      {!preview && <details className="growth-source">
        <summary>{copy.growthMethod}</summary>
        <p>{copy.growthBasis}</p>
        <p>{copy.growthDefinitions}</p>
      </details>}
    </div>
  </div>
}
