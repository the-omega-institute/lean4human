// Equal UTC day spacing. Reserve half a day on either side for the paired bars.
export function dayPosition(index: number, days: number) {
  return (index + .5) / days
}

export function growthScale(minimum: number, peak: number) {
  // Aim for four intervals. Keep a small change in large counts in proportion.
  const target = Math.max((peak - minimum) / 4, peak / 40, 1)
  const unit = 10 ** Math.floor(Math.log10(target))
  const step = [1, 2, 5, 10].map(n => n * unit).find(n => n >= target)!
  // Leave room for the glow when the lowest positive count is exactly on a tick.
  const bottom = Math.max(0, Math.floor((minimum - 1) / step) * step)
  const top = Math.ceil((minimum === peak ? peak + 1 : peak) / step) * step
  const span = top - bottom
  const ticks = Array.from({ length: span / step + 1 }, (_, i) => bottom + i * step)
  return { ticks, span, level: (value: number) => (value - bottom) / span }
}

// Monotone cubic Hermite interpolation. At a turning point the tangent is
// horizontal. Else the harmonic mean keeps both controls inside the interval.
export function growthPath(values: number[], scale: ReturnType<typeof growthScale>) {
  const y = values.map(value => (1 - scale.level(value)) * 240)
  const width = 1000 / values.length
  const slopes = y.map((v, i) => {
    const a = v - y[i - 1]
    const b = y[i + 1] - v
    if (i === 0) return b
    if (i === y.length - 1) return a
    return a * b > 0 ? 2 * a * b / (a + b) : 0
  })
  let path = ''
  for (let i = 0; i < y.length; i++) {
    const x = 1000 * dayPosition(i, y.length)
    if (i === 0) path = 'M' + x + ' ' + y[i]
    else path += ' C' + [x - 2 * width / 3, y[i - 1] + slopes[i - 1] / 3,
      x - width / 3, y[i] - slopes[i] / 3, x, y[i]].join(' ')
  }
  return path
}

export function growthAreaPath(path: string, days: number) {
  return path + ' V240 H' + 1000 * dayPosition(0, days) + 'Z'
}

export const trendKeys = ['provedProblems', 'unprovedProblems', 'disprovedProblems'] as const
export const dailyKeys = ['publishedProblems', 'firstSolutions'] as const

type TrendCounts = Record<typeof trendKeys[number], number>

// At 210–300 px plot height, a gap this small fits under a two-pixel stroke.
export function overlapsEarlierTrend(days: TrendCounts[], key: typeof trendKeys[number], span: number) {
  return trendKeys.slice(0, trendKeys.indexOf(key)).some(other =>
    days.every(day => Math.abs(day[other] - day[key]) <= span / 150))
}

export function trendChange(current: TrendCounts, previous?: TrendCounts) {
  if (!previous) return
  return {
    provedProblems: current.provedProblems - previous.provedProblems,
    unprovedProblems: current.unprovedProblems - previous.unprovedProblems,
    disprovedProblems: current.disprovedProblems - previous.disprovedProblems,
  }
}
