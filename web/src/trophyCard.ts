import { outsideBoardCounts } from './leaderboard.ts'
import type { ProofHonors } from './account.ts'
import { canonicalSiteOrigin, canonicalSiteUrl } from './agentPrompt.ts'
import { contributorLinkAllowed } from './browserPolicy.ts'
import { contributorHref, validGitHubId, type Locale } from './locale.ts'
import { contributionHeading, inscriptionDate, originByline, shortSha, type Literature, type ProofInscription } from './problems.ts'

export { canonicalSiteUrl }

type Verdict = ProofInscription['verdict']

export interface ProblemTrophySubject {
  kind: 'problem'
  locale: Locale
  problemId: string
  title: string
  status: Verdict
  inscription: ProofInscription
  categoryLabel?: string
  literatureOriginText?: string
  canonicalUrl: string
}

export interface ContributorTrophySubject {
  kind: 'contributor'
  locale: Locale
  githubId: string
  login: string
  summary: {
    acceptedSolutions: number
    formalizations: number
    openResolutions: number
    otherSourceForms?: number
    uncategorized: number
    proved: number
    disproved: number
  }
  featured?: { problemId: string; title: string; verdict: Verdict }
  canonicalUrl: string
}

export type TrophySubject = ProblemTrophySubject | ContributorTrophySubject

export function resolveProblemLiteratureOrigin({ locale, literature, source, references, copy }: {
  locale: Locale
  literature?: Literature
  source?: string | null
  references?: readonly { citation: string; locator?: string | null }[]
  copy: Record<string, string>
}): string | undefined {
  const origin = literature?.origin
  const byline = origin ? originByline(origin, locale, copy) : undefined
  const sourceText = source?.trim()
  if (!origin && sourceText) return sourceText

  const reference = references?.[origin?.referenceIndex ?? 0]
  const citation = reference?.citation.trim()
  if (!citation || byline?.includes(citation)) return byline
  const locator = reference?.locator?.trim()
  const referenceText = locator ? citation + ' ' + locator : citation
  return byline ? byline + ' — ' + referenceText : referenceText
}

export function resolveFirstSolutionCategoryLabel({ literature, status, inscriptionProofSha, copy }: {
  literature?: Literature
  status: Verdict
  inscriptionProofSha: string
  copy: Record<string, string>
}): string | undefined {
  if (literature?.contribution?.proofSha === inscriptionProofSha) return contributionHeading(literature, status, copy)
}

export function buildAccountContributorSubject(
  proofs: ProofHonors, githubIdentity: { githubId: string; login: string } | null | undefined,
  locale: Locale, origin = canonicalSiteOrigin,
): ContributorTrophySubject | null {
  const { githubId, acceptedSolutions, formalizations, openResolutions, uncategorized, otherSourceForms, proved, disproved } = proofs
  if (proofs.linked !== true || githubId === undefined
      || !contributorLinkAllowed(validGitHubId(githubId), acceptedSolutions > 0)
      || githubIdentity?.githubId !== githubId) return null
  const login = githubIdentity.login.trim()
  if (!login) return null

  return {
    kind: 'contributor', locale, githubId, login,
    summary: { acceptedSolutions, formalizations, openResolutions, uncategorized, ...(otherSourceForms === undefined ? {} : { otherSourceForms }), proved, disproved },
    canonicalUrl: canonicalSiteUrl(contributorHref(locale, githubId), origin),
  }
}

const copy = {
  en: {
    proved: 'Proved', disproved: 'Disproved', attribution: 'Lean4Human first accepted solution',
    pending: 'Attribution pending', literature: 'Original literature', verified: 'Verified (UTC)',
    accepted: 'Accepted first solutions', open: 'Open resolutions', formalizations: 'Formalizations',
    otherSourceForms: 'Other forms', outsideBoards: 'Outside the two boards', uncategorized: 'Unclassified', distribution: 'Proved / disproved', featured: 'Featured solution',
    problemNote: 'Lean4Human records first acceptance here. Cite the original literature for prior work.',
    contributorNote: 'Counts cover Lean4Human first acceptances. Cite the original literature for prior work.',
  },
  zh: {
    proved: '已证明', disproved: '已否证', attribution: 'Lean4Human 本站首证归属',
    pending: '归属待确认', literature: '原文献出处', verified: '核验日期（UTC）',
    accepted: '采纳首解', open: '开放问题解决', formalizations: '原文形式化',
    otherSourceForms: '其他形式', outsideBoards: '双榜以外', uncategorized: '待归类', distribution: '已证 / 已否证', featured: '代表作',
    problemNote: 'Lean4Human 记录本站首次合入。已有学术成果请引用原文献。',
    contributorNote: '统计范围为 Lean4Human 采纳的首解。已有学术成果请引用原文献。',
  },
}

const accent = { proved: '#6cd4a0', disproved: '#f59384', contributor: '#d4a24c' }
const palette = { background: '#0b0c0f', gold: '#d4a24c', lightGold: '#e7c278', text: '#f3ebda', muted: '#bfb5a2' }
const brand = 'LEAN4HUMAN · VERIFIED TRUTH LEDGER'
const githubIdLabel = 'GitHub ID'

type CardField = { label: string; value: string; note?: string }
type ProblemCard = {
  kind: 'problem'
  problemId: string
  seal: string
  verdict: string
  categoryLabel?: string
  literature?: CardField
  attribution: CardField
  evidence: CardField[]
}
type ContributorCard = {
  kind: 'contributor'
  identity: CardField
  metrics: CardField[]
  featured?: { label: string; title: string; problemId: string; verdict: string; color: string }
}

export interface TrophyCardModel {
  brand: string
  title: string
  titleMaxLines: number
  theme: typeof palette & { accent: string }
  canonicalUrl: string
  note: string
  content: ProblemCard | ContributorCard
}

function problemSeal(problemId: string): string {
  return /^L4H-\d{8}-\d{6}-[0-9A-F]+(?=-|$)/.exec(problemId)?.[0] ?? problemId
}

export function buildTrophyCardModel(subject: TrophySubject): TrophyCardModel {
  const labels = subject.locale === 'zh' ? copy.zh : copy.en
  const shared = { brand, canonicalUrl: subject.canonicalUrl }
  if (subject.kind === 'problem') {
    const proof = subject.inscription
    const login = proof.author?.login.trim()
    const literature = subject.literatureOriginText?.trim()
    const evidence: CardField[] = [{ label: 'SHA', value: shortSha(proof.proofSha) }]
    if (proof.pullRequestNumber) evidence.push({ label: 'PR', value: '#' + proof.pullRequestNumber })
    if (proof.runId) {
      const attempt = proof.runAttempt ? ' / ' + proof.runAttempt : ''
      evidence.push({ label: 'CI Run', value: '#' + proof.runId + attempt })
    }
    evidence.push({ label: labels.verified, value: inscriptionDate(proof) })
    return {
      ...shared, title: subject.title, titleMaxLines: 3, note: labels.problemNote,
      theme: { ...palette, accent: accent[subject.status] },
      content: {
        kind: 'problem', problemId: subject.problemId, seal: problemSeal(subject.problemId),
        verdict: labels[subject.status], categoryLabel: subject.categoryLabel,
        literature: literature ? { label: labels.literature, value: literature } : undefined,
        attribution: { label: labels.attribution, value: login ? '@' + login : labels.pending },
        evidence,
      },
    }
  }

  const { acceptedSolutions, formalizations, openResolutions, proved, disproved } = subject.summary
  const featured = subject.featured
  return {
    ...shared, title: '@' + subject.login, titleMaxLines: 1, note: labels.contributorNote,
    theme: { ...palette, accent: accent.contributor },
    content: {
      kind: 'contributor', identity: { label: githubIdLabel, value: subject.githubId },
      metrics: [
        { label: labels.accepted, value: String(acceptedSolutions), note: outsideBoardCounts(subject.summary).map(([label, count]) => labels[label] + ' ' + count).join(' · ') },
        { label: labels.open, value: String(openResolutions) },
        { label: labels.formalizations, value: String(formalizations) },
        { label: labels.distribution, value: proved + ' / ' + disproved },
      ],
      featured: featured && {
        label: labels.featured, problemId: featured.problemId, title: featured.title,
        verdict: labels[featured.verdict], color: accent[featured.verdict],
      },
    },
  }
}

export function buildTrophyFilename(subject: TrophySubject): string {
  const id = subject.kind === 'problem' ? problemSeal(subject.problemId) : subject.githubId
  const safeId = id.replace(/[^A-Za-z0-9_-]+/g, '-').slice(0, 100).replace(/^-+|-+$/g, '')
  const prefix = subject.kind === 'problem' ? 'lean4human-' : 'lean4human-contributor-'
  return prefix + (safeId || 'unknown') + '.png'
}

function oneLine(text: string): string {
  return text.replace(/\s+/g, ' ').trim()
}

function fieldText({ label, value, note }: CardField): string {
  return label + ' ' + value + (note ? ' (' + note + ')' : '')
}

function citationLines({ content, title, note }: TrophyCardModel): string[] {
  if (content.kind === 'problem') {
    return [
      [content.problemId, title, content.verdict, content.categoryLabel].filter(Boolean).join(' · '),
      fieldText(content.attribution),
      ...(content.literature ? [fieldText(content.literature)] : []),
      content.evidence.map(fieldText).join(' · '),
      note,
    ]
  }
  const { identity, metrics, featured } = content
  return [
    title + ' (' + identity.label + ': ' + identity.value + ')',
    metrics.map(fieldText).join(' · '),
    ...(featured ? [[featured.label, featured.title, featured.verdict, featured.problemId].join(' · ')] : []),
    note,
  ]
}

export function buildCitationText(subject: TrophySubject): string {
  return ['Lean4Human', ...citationLines(buildTrophyCardModel(subject)).map(oneLine), subject.canonicalUrl].join('\n')
}

export function buildGitHubReadmeSnippet(subject: TrophySubject): string {
  const lines = citationLines(buildTrophyCardModel(subject)).map(line =>
    oneLine(line).replace(/[\\`*_{}\[\]<>|~&]/g, '\\$&'))
  const permalink = subject.canonicalUrl.replace(/[\s<>]/g, character => encodeURIComponent(character))
  return ['> **Lean4Human**', '>', ...lines.map(line => '> ' + line + '  '), '> <' + permalink + '>'].join('\n')
}

const xShareBudget = 220

function xWeightedLength(text: string): number {
  let weight = 0
  // X assigns single weight to these code point ranges and double weight elsewhere.
  for (const character of text.normalize()) {
    const codePoint = character.codePointAt(0)!
    const singleWeight = codePoint <= 0x10ff || (codePoint >= 0x2000 && codePoint <= 0x200d)
      || (codePoint >= 0x2010 && codePoint <= 0x201f) || (codePoint >= 0x2032 && codePoint <= 0x2037)
    weight += singleWeight ? 1 : 2
  }
  return weight
}

export function buildVoluntaryXShareUrl(subject: TrophySubject): string {
  const { content, canonicalUrl } = buildTrophyCardModel(subject)
  const login = (subject.kind === 'problem' ? subject.inscription.author?.login : subject.login)?.trim()
  const github = login ? 'GitHub: ' + login : undefined
  const text = content.kind === 'problem'
    ? ['Lean4Human', content.seal + ' (' + content.verdict + ')', github ?? content.attribution.value,
      content.literature?.value].filter(Boolean).join(' · ')
    : ['Lean4Human', github, fieldText(content.metrics[0])].filter(Boolean).join(' · ')
  const url = new URL('https://x.com/intent/tweet')
  url.searchParams.set('text', wrapTrophyText(text, xShareBudget, 1, xWeightedLength)[0] ?? '')
  url.searchParams.set('url', canonicalUrl)
  return url.href
}

function segmentGraphemes(text: string): string[] {
  if (typeof Intl !== 'undefined' && typeof Intl.Segmenter === 'function') {
    const segmenter = new Intl.Segmenter(undefined, { granularity: 'grapheme' })
    return Array.from(segmenter.segment(text), ({ segment }) => segment)
  }
  return Array.from(text)
}

export function wrapTrophyText(
  text: string, maxWidth: number, maxLines: number, measure: (text: string) => number,
): string[] {
  if (maxWidth <= 0 || maxLines <= 0) return []
  const lines: string[] = []
  const tokens = oneLine(text).matchAll(/\p{Script=Han}\p{Mark}*[，。！？；：、）】」』》]*|[^\s\p{Script=Han}]+| /gu)
  let line = ''
  let space = ''

  function nextLine() {
    lines.push(line)
    line = ''
    return lines.length < maxLines
  }

  function truncate() {
    if (measure('…') > maxWidth) return lines
    const last = lines.pop() ?? ''
    const parts = segmentGraphemes(last)
    while (measure(parts.join('').trimEnd() + '…') > maxWidth) parts.pop()
    lines.push(parts.join('').trimEnd() + '…')
    return lines
  }

  for (const [token] of tokens) {
    if (token === ' ') {
      space = line ? ' ' : ''
      continue
    }
    const candidate = line + space + token
    space = ''
    if (measure(candidate) <= maxWidth) {
      line = candidate
      continue
    }
    if (line && !nextLine()) return truncate()
    for (const segment of segmentGraphemes(token)) {
      if (measure(line + segment) > maxWidth) {
        if (!line || !nextLine()) return truncate()
        if (measure(segment) > maxWidth) return truncate()
      }
      line += segment
    }
  }
  if (line) lines.push(line)
  return lines
}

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
