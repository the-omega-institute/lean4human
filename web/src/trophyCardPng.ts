import { buildTrophyCardModel, fieldText, problemSeal, wrapTrophyText, type TrophyCardModel, type TrophySubject } from './trophyCard.ts'

type ProblemCard = Extract<TrophyCardModel['content'], { kind: 'problem' }>
type ContributorCard = Extract<TrophyCardModel['content'], { kind: 'contributor' }>
type WorkCard = Extract<TrophyCardModel['content'], { kind: 'paper_work' }>

export const TROPHY_CARD_WIDTH = 1200
export const TROPHY_CARD_HEIGHT = 630

const sans = '"Inter Tight Variable", "Inter Tight", "Inter Variable", Inter, "Geist Variable", Geist, "PingFang SC", "Noto Sans CJK SC", sans-serif'
const mono = 'ui-monospace, SFMono-Regular, Menlo, monospace'
const left = 72
const right = TROPHY_CARD_WIDTH - left
const contentWidth = right - left

type Point = readonly [number, number]

function trace(ctx: CanvasRenderingContext2D, points: readonly Point[], closed = false) {
  ctx.beginPath()
  ctx.moveTo(...points[0])
  for (const point of points.slice(1)) ctx.lineTo(...point)
  if (closed) ctx.closePath()
}

function octagon(left: number, top: number, right: number, bottom: number, cut: number): Point[] {
  return [
    [left + cut, top], [right - cut, top], [right, top + cut], [right, bottom - cut],
    [right - cut, bottom], [left + cut, bottom], [left, bottom - cut], [left, top + cut],
  ]
}

function write(ctx: CanvasRenderingContext2D, text: string, x: number, y: number, width: number,
  font: string, color: string, rows = 1, leading = 0): number {
  ctx.font = font
  ctx.fillStyle = color
  const lines = wrapTrophyText(text, width, rows, value => ctx.measureText(value).width)
  lines.forEach((line, index) => ctx.fillText(line, x, y + index * leading))
  return lines.length
}

function drawFrame(ctx: CanvasRenderingContext2D, theme: TrophyCardModel['theme']) {
  const width = TROPHY_CARD_WIDTH
  const height = TROPHY_CARD_HEIGHT
  ctx.fillStyle = theme.background
  ctx.fillRect(0, 0, width, height)
  const glow = ctx.createRadialGradient(920, 125, 0, 920, 125, 640)
  glow.addColorStop(0, theme.accent + '12')
  glow.addColorStop(1, theme.accent + '00')
  ctx.fillStyle = glow
  ctx.fillRect(0, 0, width, height)

  ctx.strokeStyle = 'rgba(212, 162, 76, 0.45)'
  ctx.strokeRect(15.5, 15.5, width - 31, height - 31)
  ctx.strokeStyle = 'rgba(231, 194, 120, 0.22)'
  trace(ctx, octagon(26.5, 26.5, width - 26.5, height - 26.5, 17), true)
  ctx.stroke()
  ctx.strokeStyle = theme.gold + 'ba'
  for (const [x, y] of [[0, 0], [width, 0], [0, height], [width, height]]) {
    ctx.save()
    ctx.translate(x, y)
    ctx.scale(x ? -1 : 1, y ? -1 : 1)
    trace(ctx, [[16, 51], [16, 16], [51, 16]])
    ctx.stroke()
    trace(ctx, [[22, 38], [34, 22], [46, 22]])
    ctx.stroke()
    trace(ctx, [[31, 42], [42, 31]])
    ctx.stroke()
    ctx.restore()
  }
}

function drawBrandMark(ctx: CanvasRenderingContext2D, theme: TrophyCardModel['theme']) {
  // Match the BrandMark viewBox with explicit points for Canvas 2D.
  ctx.save()
  ctx.translate(left, 55)
  ctx.scale(1.55, 1.55)
  trace(ctx, octagon(1.5, 1.5, 30.5, 30.5, 8), true)
  ctx.fillStyle = theme.background
  ctx.fill()
  ctx.strokeStyle = theme.gold
  ctx.lineWidth = 2
  ctx.stroke()
  trace(ctx, octagon(4.6, 4.6, 27.4, 27.4, 6), true)
  ctx.strokeStyle = theme.lightGold + '47'
  ctx.lineWidth = 0.75
  ctx.stroke()
  trace(ctx, [[8.6, 9.5], [8.6, 22.5]])
  ctx.moveTo(8.6, 16)
  ctx.lineTo(17, 16)
  ctx.strokeStyle = theme.lightGold
  ctx.lineWidth = 2.6
  ctx.lineCap = 'square'
  ctx.stroke()
  trace(ctx, [[21, 12.2], [24.8, 16], [21, 19.8], [17.2, 16]], true)
  ctx.fillStyle = theme.lightGold
  ctx.fill()
  ctx.restore()
}

function drawProblem(ctx: CanvasRenderingContext2D, model: TrophyCardModel, card: ProblemCard) {
  const { theme } = model
  const badgeFont = '650 19px ' + sans
  ctx.font = badgeFont
  const badgeWidth = Math.ceil(ctx.measureText(card.verdict).width) + 30
  trace(ctx, octagon(left, 138, left + badgeWidth, 174, 6), true)
  ctx.fillStyle = theme.accent + '15'
  ctx.fill()
  ctx.strokeStyle = theme.accent + '92'
  ctx.stroke()
  write(ctx, card.verdict, left + 15, 145, badgeWidth - 27, badgeFont, theme.accent)
  if (card.categoryLabel) {
    write(ctx, card.categoryLabel, left + badgeWidth + 16, 147, contentWidth - badgeWidth - 16, '500 18px ' + sans, theme.lightGold)
  }
  const rows = write(ctx, model.title, left, 193, contentWidth, '650 50px ' + sans, theme.text, model.titleMaxLines, 55)
  if (card.literature) {
    write(ctx, fieldText(card.literature), left, 201 + rows * 55, contentWidth, '400 20px ' + sans, theme.muted, 2, 23)
  }
  write(ctx, card.attribution.label, left, 420, contentWidth, '500 16px ' + sans, theme.lightGold)
  write(ctx, card.attribution.value, left, 442, contentWidth, '630 38px ' + sans, theme.text)

  ctx.strokeStyle = theme.gold + '65'
  trace(ctx, [[left, 496.5], [right, 496.5]])
  ctx.stroke()
  const fieldWidth = contentWidth / card.evidence.length
  card.evidence.forEach(({ label, value }, index) => {
    const x = left + index * fieldWidth
    write(ctx, label, x, 509, fieldWidth - 12, '500 14px ' + sans, theme.muted)
    write(ctx, value, x, 529, fieldWidth - 12, '16px ' + mono, theme.lightGold)
  })
}

function drawContributor(ctx: CanvasRenderingContext2D, model: TrophyCardModel, card: ContributorCard) {
  const { theme } = model
  write(ctx, model.title, left, 126, contentWidth, '660 64px ' + sans, theme.text, model.titleMaxLines)
  write(ctx, fieldText(card.identity), left, 204, contentWidth, '18px ' + mono, theme.lightGold)

  const gap = 13
  const width = (contentWidth - 3 * gap) / 4
  card.metrics.forEach(({ label, value, note }, index) => {
    const x = left + index * (width + gap)
    trace(ctx, octagon(x + 0.5, 253.5, x + width - 0.5, 380.5, 8), true)
    ctx.fillStyle = theme.gold + '0a'
    ctx.fill()
    ctx.strokeStyle = theme.gold + '59'
    ctx.stroke()
    write(ctx, label, x + 18, 267, width - 36, '520 18px ' + sans, theme.lightGold)
    write(ctx, value, x + 18, 293, width - 36, '625 43px ' + sans, theme.text)
    if (note) write(ctx, note, x + 18, 350, width - 36, '15px ' + sans, theme.muted)
  })

  if (card.featured) {
    const { label, title, problemId, verdict, color } = card.featured
    write(ctx, label + ' · ' + problemSeal(problemId), left, 413, contentWidth - 140, '500 16px ' + sans, theme.lightGold)
    ctx.textAlign = 'right'
    write(ctx, verdict, right, 413, 130, '600 16px ' + sans, color)
    ctx.textAlign = 'left'
    write(ctx, title, left, 439, contentWidth, '620 29px ' + sans, theme.text, 2, 32)
  }

  ctx.strokeStyle = theme.gold + '65'
  trace(ctx, [[left, 532.5], [right, 532.5]])
  ctx.stroke()
}

// Mini astrolabe: tick ring, four proportional kind arcs and the total at the core.
function drawAstrolabe(ctx: CanvasRenderingContext2D, model: TrophyCardModel, card: WorkCard, cx: number, cy: number) {
  const { theme } = model
  ctx.save()
  ctx.lineWidth = 1
  ctx.strokeStyle = theme.gold + '55'
  ctx.beginPath()
  ctx.arc(cx, cy, 118, 0, Math.PI * 2)
  ctx.stroke()
  for (let tick = 0; tick < 72; tick += 1) {
    const angle = tick / 72 * Math.PI * 2
    const inner = tick % 6 === 0 ? 106 : 112
    ctx.beginPath()
    ctx.moveTo(cx + inner * Math.sin(angle), cy - inner * Math.cos(angle))
    ctx.lineTo(cx + 118 * Math.sin(angle), cy - 118 * Math.cos(angle))
    ctx.strokeStyle = theme.gold + (tick % 6 === 0 ? '90' : '40')
    ctx.stroke()
  }
  ctx.strokeStyle = theme.gold + '30'
  ctx.setLineDash([3, 6])
  ctx.beginPath()
  ctx.arc(cx, cy, 70, 0, Math.PI * 2)
  ctx.stroke()
  ctx.setLineDash([])

  const total = card.metrics.reduce((sum, metric) => sum + metric.count, 0)
  const present = card.metrics.filter(metric => metric.count > 0)
  const gap = present.length > 1 ? 0.06 : 0
  let start = 0
  ctx.lineWidth = 11
  ctx.lineCap = 'butt'
  for (const metric of present) {
    const sweep = metric.count / total * (Math.PI * 2 - gap * present.length)
    ctx.beginPath()
    ctx.arc(cx, cy, 90, start - Math.PI / 2, start + sweep - Math.PI / 2)
    ctx.strokeStyle = metric.color
    ctx.stroke()
    start += sweep + gap
  }
  if (!present.length) {
    ctx.beginPath()
    ctx.arc(cx, cy, 90, 0, Math.PI * 2)
    ctx.strokeStyle = theme.gold + '35'
    ctx.stroke()
  }
  ctx.restore()

  trace(ctx, octagon(cx - 52, cy - 52, cx + 52, cy + 52, 15), true)
  ctx.fillStyle = theme.background
  ctx.fill()
  ctx.strokeStyle = theme.gold
  ctx.lineWidth = 1.5
  ctx.stroke()
  ctx.lineWidth = 1
  ctx.textAlign = 'center'
  write(ctx, card.total.value, cx, cy - 30, 96, '650 40px ' + sans, theme.text)
  write(ctx, card.total.label, cx, cy + 16, 96, '500 13px ' + sans, theme.lightGold)
  ctx.textAlign = 'left'
}

function drawWork(ctx: CanvasRenderingContext2D, model: TrophyCardModel, card: WorkCard) {
  const { theme } = model
  const textWidth = contentWidth - 300
  const rows = write(ctx, model.title, left, 136, textWidth, '650 44px ' + sans, theme.text, model.titleMaxLines, 50)
  const sourceY = 150 + rows * 50
  const sourceColor = card.source.confirmed ? theme.lightGold : theme.muted
  write(ctx, card.source.value, left, sourceY, textWidth, '600 18px ' + sans, sourceColor)
  if (card.source.note) {
    write(ctx, card.source.note.replace(/^https?:\/\//i, ''), left, sourceY + 26, textWidth, '15px ' + mono, theme.muted)
  }
  drawAstrolabe(ctx, model, card, right - 122, 226)

  const gap = 13
  const width = (contentWidth - 3 * gap) / 4
  card.metrics.forEach(({ label, value, color }, index) => {
    const x = left + index * (width + gap)
    trace(ctx, octagon(x + 0.5, 362.5, x + width - 0.5, 456.5, 8), true)
    ctx.fillStyle = theme.gold + '0a'
    ctx.fill()
    ctx.strokeStyle = theme.gold + '59'
    ctx.stroke()
    ctx.fillStyle = color
    ctx.fillRect(x + 18, 381, 10, 10)
    write(ctx, label, x + 36, 377, width - 54, '520 17px ' + sans, theme.lightGold)
    write(ctx, value, x + 18, 404, width - 36, '625 38px ' + sans, theme.text)
  })

  if (card.nodes) write(ctx, fieldText(card.nodes), left, 472, contentWidth, '500 16px ' + sans, theme.muted)
  const seal = [card.curator, card.corrections].filter(field => field !== undefined).map(fieldText).join(' · ')
  if (seal) write(ctx, seal, left, 498, contentWidth, '16px ' + mono, theme.lightGold)

  ctx.strokeStyle = theme.gold + '65'
  trace(ctx, [[left, 532.5], [right, 532.5]])
  ctx.stroke()
}

export function renderTrophyCard(canvas: HTMLCanvasElement, subject: TrophySubject): void {
  const model = buildTrophyCardModel(subject)
  canvas.width = TROPHY_CARD_WIDTH
  canvas.height = TROPHY_CARD_HEIGHT
  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('Canvas 2D is unavailable')
  const { theme, content } = model
  ctx.textBaseline = 'top'
  drawFrame(ctx, theme)
  drawBrandMark(ctx, theme)
  write(ctx, model.brand, left + 65, 71, 530, '600 17px ' + mono, theme.lightGold)
  if (content.kind === 'problem') {
    ctx.textAlign = 'right'
    write(ctx, content.seal, right, 73, 410, '15px ' + mono, theme.muted)
    ctx.textAlign = 'left'
    drawProblem(ctx, model, content)
  } else if (content.kind === 'paper_work') {
    ctx.textAlign = 'right'
    write(ctx, 'WORK ' + content.workId, right, 73, 360, '15px ' + mono, theme.muted)
    ctx.textAlign = 'left'
    drawWork(ctx, model, content)
  } else {
    drawContributor(ctx, model, content)
  }
  write(ctx, model.canonicalUrl.replace(/^https?:\/\//i, ''), left, 557, contentWidth, '15px ' + mono, theme.lightGold)
  write(ctx, model.note, left, 580, contentWidth, '14px ' + sans, theme.muted)
}

export async function waitForCardFonts(timeoutMs = 1500): Promise<void> {
  const ready = typeof document !== 'undefined' && document.fonts?.ready
  if (!ready) return

  let timer: ReturnType<typeof setTimeout> | undefined
  const timeout = new Promise<void>(resolve => { timer = setTimeout(resolve, timeoutMs) })
  await Promise.race([Promise.resolve(ready).catch(() => undefined), timeout])
    .finally(() => clearTimeout(timer))
}

export async function exportTrophyCardPng(subject: TrophySubject): Promise<Blob> {
  await waitForCardFonts()
  const canvas = document.createElement('canvas')
  renderTrophyCard(canvas, subject)
  return new Promise((resolve, reject) => {
    canvas.toBlob(blob => {
      if (blob) resolve(blob)
      else reject(new Error('Could not export the trophy card as PNG'))
    }, 'image/png')
  })
}
