import type { Locale } from './locale.ts'
import { bylineOrcid } from './paperCitation.ts'
import agreement from '../../api/src/research-agreement.json' with { type: 'json' }

export const researchScopes = ['research', 'proof', 'inventory', 'paper', 'joint', 'identity', 'transfer', 'github', 'zenodo'] as const
export type ResearchScope = typeof researchScopes[number]

export const agentPromptModes = ['research', 'auto', 'formalize', 'open'] as const
export type AgentPromptMode = (typeof agentPromptModes)[number]
export const agentSkillsRepository = 'https://github.com/the-omega-institute/lean4human-agent-skills'
const cmaResearchUrl = 'https://cma.nyxid.ai/'
const accountSkillSource = 'https://github.com/the-omega-institute/lean4human/blob/dev/.agents/skills/chrono-app-participate/SKILL.md'
export const canonicalSiteOrigin = 'https://lean4human.org'

function siteOrigin(value: string): string {
  if (value.trim() !== value || !/^https?:\/\/[^\s/?#@\\]+\/*$/i.test(value)) return canonicalSiteOrigin
  try {
    return new URL(value).origin
  } catch {
    return canonicalSiteOrigin
  }
}

export function canonicalSiteUrl(path: string, origin = canonicalSiteOrigin): string {
  return new URL(siteOrigin(origin) + '/' + path.replace(/^\/+/, '')).href
}

export type ResearchTask = {
  skill: 'lean4human-auto' | 'lean4human-prove' | 'lean4human-paper-submit' | 'lean4human-paper-review' | 'lean4human-pr-paper'
  goal: AgentPromptMode | 'target' | 'update' | 'submit' | 'revise' | 'comment' | 'review' | 'nomination' | 'writeup'
  argument?: string
  details?: string
  route?: 'github' | 'private' | 'account'
  proofOnly?: boolean
  researchScopes?: readonly ResearchScope[]
  community?: boolean
  byline?: ResearchByline
  site?: string
}

export type SkillTask = ResearchTask | { skill: 'chrono-app-participate'; goal: string }

export type ResearchByline = { name: string; orcid: string }

export function bylineName(raw: string) {
  if (/[\p{Cc}\p{Bidi_Control}\u2028\u2029]/u.test(raw)) return null
  const name = raw.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '')
  return [...name].length <= 100 ? name : null
}

export function publicByline({ name, orcid }: ResearchByline): ResearchByline | 'invalidName' | 'invalidOrcid' {
  const clean = bylineName(name)
  if (!clean) return 'invalidName'
  const id = orcid.trim() ? bylineOrcid(orcid) : ''
  return id === null ? 'invalidOrcid' : { name: clean, orcid: id }
}

export function validResearchScopes(scopes: readonly ResearchScope[]) {
  const has = (scope: ResearchScope) => scopes.includes(scope)
  return has('research') && researchScopes.filter(has).length === scopes.length &&
    (!has('joint') || has('paper')) &&
    (!has('github') || has('identity') && has('transfer') && has('paper')) &&
    (!has('zenodo') || has('github') && has('joint'))
}

// The home dialog, account write and copied goal must all use the same decision.
// Keep invalid combinations invalid rather than silently repairing them on copy.
export function researchProposal(scopes: readonly ResearchScope[], author?: ResearchByline): {
  scopes: ResearchScope[]
  byline?: ResearchByline
  error?: 'invalidName' | 'invalidOrcid'
} {
  if (!scopes.includes('github') || !validResearchScopes(scopes)) return { scopes: [...scopes] }
  if (!author || bylineName(author.name) === '') {
    return { scopes: scopes.filter(scope => scope === 'research' || scope === 'proof' || scope === 'inventory') }
  }
  const byline = publicByline(author)
  return typeof byline === 'string' ? { scopes: [...scopes], error: byline } : { scopes: [...scopes], byline }
}

function researchMandate(scopes: readonly ResearchScope[] = [], copy: Record<string, string>) {
  if (!validResearchScopes(scopes)) return copy.agentPrivate
  const zh = copy.agentAgreementPath.startsWith('/zh/')
  const terms = agreement[zh ? 'zh' : 'en']
  const has = (scope: ResearchScope) => scopes.includes(scope)
  const uses = researchScopes.filter(has).flatMap(scope => {
    switch (scope) {
      case 'research': return [copy.directResearch]
      case 'proof': return [copy.directProof]
      case 'paper': return [copy.directPaper]
      case 'joint': return [copy.directJoint]
      case 'identity': return has('github') ? [] : [terms.identity + (zh ? '。' : '.')]
      case 'transfer': return has('github') ? [] : [copy.directTransfer]
      case 'github': return [copy.directPublish]
      case 'zenodo': return [copy.directArchive]
      case 'inventory': return [terms.inventory + (zh ? '。' : '.')]
    }
  })
  if (scopes.length === 1) uses.push(copy.agentPrivate)
  else if (scopes.length < researchScopes.length) uses.push(copy.directLimited)
  if (has('proof') || has('inventory') || has('github')) uses.push(copy.directLicense)
  return uses.join(zh ? '' : ' ')
}

export function communityTasks(scopes: readonly ResearchScope[], copy: Record<string, string>) {
  if (scopes.includes('inventory')) return scopes.includes('proof') ? copy.communityAll : copy.communityInventory
  return scopes.includes('proof') ? copy.communityProof : ''
}

function researchGoal(task: ResearchTask, copy: Record<string, string>) {
  const goal = copy['agentGoal_' + task.goal]
  const research = task.skill === 'lean4human-auto' && task.goal === 'research'
  const solve = task.skill === 'lean4human-prove' || task.skill === 'lean4human-pr-paper'
  if (!research && !solve) return goal
  const link = canonicalSiteUrl(copy.agentAgreementPath, task.site)
  if (task.route === 'private') return [copy.agentGoal_private, copy.agentPrivate, link].join(' ')
  const proofOnly = task.proofOnly || task.goal === 'formalize' || task.goal === 'update'
  // A signed task, including one with no current permissions, cannot fall back to a public pass.
  if (task.route === 'github' && task.researchScopes === undefined) {
    return [research ? copy.agentGoal_github : goal, copy.agentGithub,
      proofOnly ? copy.agentProofOnly : copy.agentGithubPaper,
      !proofOnly && task.goal !== 'writeup' && copy.agentIndependentLean, link].filter(Boolean).join(' ')
  }
  if (!research) return task.route === 'account'
    ? [goal, copy.agentAccountTask, proofOnly && copy.agentProofOnly, link].filter(Boolean).join(' ') : goal
  const { scopes, byline, error } = researchProposal(task.researchScopes ?? [], task.byline)
  const limits = error ? copy.agentPrivate : researchMandate(scopes, copy)
  if (limits === copy.agentPrivate) return [goal, limits, link].join(' ')
  const tasks = task.community ? communityTasks(scopes, copy) : ''
  const lines = [goal]
  if (tasks) lines.push(copy.directCommunity.replace('{tasks}', tasks))
  lines.push(limits)
  if (byline) {
    lines.push(copy.directByline.replace('{name}', () => JSON.stringify(byline.name)))
    if (byline.orcid) lines.push(copy.directOrcid.replace('{orcid}', byline.orcid))
  } else if (scopes.length > 1 && !scopes.includes('paper')) {
    lines.push(copy.directNoPaper)
  }
  return [...lines, link].join('\n')
}

export function buildGoalPrompt(task: SkillTask, copy: Record<string, string>) {
  const account = task.skill === 'chrono-app-participate'
  const source = account ? accountSkillSource : agentSkillsRepository
  const skill = !account && task.argument
    ? task.skill + (task.goal === 'nomination' ? ' ' + task.argument : ' (' + task.argument + ')')
    : task.skill
  const goal = account ? task.goal : researchGoal(task, copy)
  const header = copy.agentGoal.replace('{skill}', () => skill).replace('{goal}', () => goal)
  const updates = account ? copy.agentAccountUpdates : copy.agentUpdates
  const text = ['/goal ' + header, !account && task.details, updates, source].filter(Boolean).join('\n')
  const cmaHref = task.skill === 'lean4human-auto' && task.goal === 'research' && !task.argument && !task.details
    ? cmaResearchUrl : undefined
  return { text, source, cmaHref }
}

export function buildAgentParticipationPrompt(mode: AgentPromptMode): ResearchTask {
  return mode === 'research' ? { skill: 'lean4human-auto', goal: mode }
    : { skill: 'lean4human-prove', goal: mode, argument: 'mode=' + mode }
}

export function paperSubmitPrompt(previousRound?: string): ResearchTask {
  return previousRound
    ? { skill: 'lean4human-paper-submit', goal: 'revise', argument: 'supersedes=' + previousRound }
    : { skill: 'lean4human-paper-submit', goal: 'submit' }
}

export const paperReviewPrompt: ResearchTask = { skill: 'lean4human-paper-review', goal: 'review' }

export function nominationPrompt(id: string): ResearchTask {
  return { skill: 'lean4human-paper-submit', goal: 'nomination', argument: 'nomination=' + id }
}

export function paperCommentPrompt(locale: Locale, roundId: string, locator?: string): ResearchTask {
  const label = locale === 'zh' ? '原文定位' : 'Source locator'
  return {
    skill: 'lean4human-paper-submit', goal: 'comment', argument: 'comment=' + roundId,
    details: locator ? label + ' · ' + JSON.stringify(locator) : undefined,
  }
}
