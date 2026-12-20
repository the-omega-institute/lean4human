// Equal UTC day spacing. Reserve half a day on either side for the paired bars.
export function dayPosition(index: number, days: number) {
  return (index + .5) / days
}

export function growthScale(peak: number) {
  const magnitude = 10 ** Math.floor(Math.log10(Math.max(peak / 4, 1)))
  const step = Math.ceil(peak / 4 / magnitude) * magnitude || 1
  const top = Math.max(1, Math.ceil(peak / step)) * step
  return { top, ticks: Array.from({ length: top / step + 1 }, (_, i) => i * step) }
}

// Monotone cubic Hermite interpolation. At a turning point the tangent is
// horizontal. Else the harmonic mean keeps both controls inside the interval.
export function growthPath(values: number[], top: number) {
  const y = values.map(value => (1 - value / top) * 240)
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

export function growthAreaPath(values: number[], top: number) {
  const path = growthPath(values, top)
  const first = 1000 * dayPosition(0, values.length)
  const last = 1000 * dayPosition(values.length - 1, values.length)
  return path + ' L' + last + ' 240 L' + first + ' 240 Z'
}

export const trendKeys = ['provedProblems', 'unprovedProblems', 'disprovedProblems'] as const
export const dailyKeys = ['publishedProblems', 'firstSolutions'] as const

type TrendCounts = Record<typeof trendKeys[number], number>

export function trendChange(current: TrendCounts, previous?: TrendCounts) {
  if (!previous) return
  return {
    provedProblems: current.provedProblems - previous.provedProblems,
    unprovedProblems: current.unprovedProblems - previous.unprovedProblems,
    disprovedProblems: current.disprovedProblems - previous.disprovedProblems,
  }
}
